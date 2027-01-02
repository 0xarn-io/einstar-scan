//! What was done to a mesh, step by step, to take it back and do it again. It is kept beside the
//! mesh and never changes it: the file holds one record after the other, each with what an edit
//! took away and what it put there.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::volume::Corner;

pub const FILE: &str = "edits.bin";
const MAGIC: &[u8; 8] = b"EINEDIT1";
/// Magic and the number of the mesh.
const HEAD: u64 = 16;
/// Kinds of records: an edit, and how many of the edits hold from here on.
/// An edit that comes after some were taken back takes their place.
const EDIT: u32 = 1;
const HOLDS: u32 = 2;

/// An edit: what it took away and what it put there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    /// What the button was called.
    pub name: String,
    /// The triangles that went, by number, in order.
    pub gone: Vec<u32>,
    /// What came after the last corner and triangle there were.
    pub corners: Vec<Corner>,
    pub triangles: Vec<[u32; 3]>,
    /// Corners that are others now. While the edit does not hold these are the new ones, and
    /// while it does, the ones there were.
    pub moved: Vec<(u32, Corner)>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.gone.is_empty() && self.triangles.is_empty() && self.moved.is_empty()
    }
}

/// Edits and how many of them hold. Those after that were taken back.
#[derive(Default)]
pub struct History {
    pub edits: Vec<Change>,
    pub holds: usize,
    /// None in tests, where nothing is kept.
    file: Option<PathBuf>,
    /// Which mesh they are of.
    mesh: u64,
    /// Where what was written well ends; 0 while there is no file of this mesh.
    end: u64,
}

/// What a history had when it was put aside; see `History::aside`.
pub struct Aside {
    pub from: usize,
    undone: Vec<Change>,
    file: Option<PathBuf>,
}

/// A number that tells one piece of data from others.
fn sum(data: &[u8], from: u64) -> u64 {
    let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    let (words, rest) = data.as_chunks::<8>();
    let h = words.iter().fold(from ^ data.len() as u64, |h, w| mix(h, u64::from_le_bytes(*w)));
    let h = rest.iter().fold(h, |h, b| mix(h, u64::from(*b)));
    (h ^ h >> 32).wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ h >> 29
}

/// The same for a mesh.
pub fn number(corners: &[Corner], triangles: &[[u32; 3]]) -> u64 {
    const SOME: usize = 1 << 16;
    let word = |h: u64, v: &u32| (h ^ u64::from(*v)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    let a: Vec<u64> = corners.par_chunks(SOME).map(|c| c.iter().flatten().fold(1, word)).collect();
    let b: Vec<u64> = triangles.par_chunks(SOME).map(|t| t.iter().flatten().fold(2, word)).collect();
    a.iter().chain(&b).fold((corners.len() as u64) << 32 ^ triangles.len() as u64, |h, v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29))
}

/// Writes numbers one after the other.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn word(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }

    fn words<'a>(&mut self, count: usize, all: impl Iterator<Item = &'a u32>) {
        self.word(count as u32);
        all.for_each(|v| self.word(*v));
    }
}

/// Reads them again; None when they are not there.
struct In<'a>(&'a [u8]);

impl In<'_> {
    fn word(&mut self) -> Option<u32> {
        let (word, rest) = self.0.split_at_checked(4)?;
        self.0 = rest;
        Some(u32::from_le_bytes(word.try_into().ok()?))
    }

    /// A count and then so many times `N` words.
    fn lots<const N: usize>(&mut self) -> Option<Vec<[u32; N]>> {
        let count = self.word()? as usize;
        let (now, rest) = self.0.split_at_checked(count.checked_mul(4 * N)?)?;
        self.0 = rest;
        Some(now.chunks_exact(4 * N).map(|c| std::array::from_fn(|k| u32::from_le_bytes(c[4 * k..][..4].try_into().expect("four bytes")))).collect())
    }
}

impl Change {
    fn bytes(&self) -> Vec<u8> {
        let mut out = Out::default();
        out.word(self.name.len() as u32);
        out.0.extend(self.name.as_bytes());
        // Mostly long runs.
        let runs: Vec<[u32; 2]> = self.gone.chunk_by(|a, b| a + 1 == *b).map(|r| [r[0], r.len() as u32]).collect();
        out.words(runs.len(), runs.iter().flatten());
        out.words(self.corners.len(), self.corners.iter().flatten());
        out.words(self.triangles.len(), self.triangles.iter().flatten());
        out.word(self.moved.len() as u32);
        self.moved.iter().for_each(|(i, c)| [*i].iter().chain(c).for_each(|v| out.word(*v)));
        out.0
    }

    /// Of a mesh with so many triangles.
    fn read(data: &[u8], triangles: usize) -> Option<Self> {
        let mut from = In(data);
        let length = from.word()? as usize;
        let (name, rest) = from.0.split_at_checked(length)?;
        from.0 = rest;
        let name = String::from_utf8(name.to_vec()).ok()?;
        let mut gone = Vec::new();
        for [first, count] in from.lots::<2>()? {
            let end = first.checked_add(count)?;
            // Nothing that is not there can go, nor anything twice. Otherwise a few bytes could ask for all the memory.
            if end as usize > triangles || count as usize > triangles - gone.len() {
                return None;
            }
            gone.extend(first..end);
        }
        let (corners, triangles) = (from.lots::<4>()?, from.lots::<3>()?);
        let moved = from.lots::<5>()?.into_iter().map(|[i, a, b, c, d]| (i, [a, b, c, d])).collect();
        from.0.is_empty().then_some(Change { name, gone, corners, triangles, moved })
    }

    /// Whether it goes with a mesh of so many corners and triangles. Counts its own along.
    fn fits(&self, corners: &mut usize, triangles: &mut usize) -> bool {
        let (c, t) = (*corners + self.corners.len(), *triangles + self.triangles.len());
        let fits = self.gone.iter().all(|&i| (i as usize) < *triangles)
            && self.gone.is_sorted_by(|a, b| a < b)
            && self.triangles.iter().flatten().all(|&i| (i as usize) < c)
            && self.moved.iter().all(|m| (m.0 as usize) < *corners);
        (*corners, *triangles) = (c, t);
        fits
    }
}

fn record(kind: u32, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 20);
    out.extend(kind.to_le_bytes());
    out.extend((data.len() as u64).to_le_bytes());
    out.extend(data);
    out.extend(sum(data, u64::from(kind)).to_le_bytes());
    out
}

impl History {
    /// For a mesh nothing was done to yet. Its file is made with the first edit.
    pub fn new(dir: &Path, mesh: u64) -> Self {
        History { file: Some(dir.join(FILE)), mesh, ..History::default() }
    }

    /// Whether there are edits of some mesh in this folder, also when that cannot be told now.
    pub fn there(dir: &Path) -> bool {
        !matches!(dir.join(FILE).try_exists(), Ok(false))
    }

    /// Forgets them for good, as the mesh they were of is no longer there.
    pub fn remove(dir: &Path) {
        if let Err(e) = std::fs::remove_file(dir.join(FILE)) && e.kind() != std::io::ErrorKind::NotFound {
            // They are not of the mesh there is, which the next one who reads them sees.
            eprintln!("{FILE}: {e}");
        }
    }

    /// Those kept in this folder, none of which are done yet: also says how many held. They must
    /// be of the mesh with this number, corners and triangles. What was written last may be cut
    /// off; everything before that counts.
    pub fn load(dir: &Path, mesh: u64, corners: usize, triangles: usize) -> std::io::Result<(Self, usize)> {
        let (mut history, mut data) = (History::new(dir, mesh), Vec::new());
        match File::open(dir.join(FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((history, 0)),
            file => file?.read_to_end(&mut data)?,
        };
        let head = [MAGIC.as_slice(), &mesh.to_le_bytes()].concat();
        let (mut at, mut holds) = (HEAD as usize, 0);
        if !data.starts_with(&head) {
            return Ok((history, 0));
        }
        // How many corners and triangles there are after each edit.
        let mut sizes = vec![(corners, triangles)];
        loop {
            let mut read = || {
                let rest = &data[at..];
                let (kind, rest) = rest.split_at_checked(4)?;
                let (length, rest) = rest.split_at_checked(8)?;
                let kind = u32::from_le_bytes(kind.try_into().ok()?);
                let (inside, rest) = rest.split_at_checked(usize::try_from(u64::from_le_bytes(length.try_into().ok()?)).ok()?)?;
                let check = rest.get(..8)?;
                (sum(inside, u64::from(kind)).to_le_bytes() == check).then_some(())?;
                if kind == EDIT {
                    let (mut corners, mut triangles) = sizes[holds];
                    let edit = Change::read(inside, triangles).filter(|e| e.fits(&mut corners, &mut triangles))?;
                    history.edits.truncate(holds);
                    sizes.truncate(holds + 1);
                    history.edits.push(edit);
                    sizes.push((corners, triangles));
                    holds = history.edits.len();
                } else {
                    holds = In(inside).word().map(|n| n as usize).filter(|n| kind == HOLDS && *n <= history.edits.len())?;
                }
                Some(at + 20 + inside.len())
            };
            match read() {
                Some(end) => at = end,
                None => break,
            }
        }
        history.end = at as u64;
        Ok((history, holds))
    }

    /// Keeps nothing in the file from here on, until `back`: several edits are tried that
    /// are to become one, or none.
    pub fn aside(&mut self) -> Aside {
        Aside { from: self.holds, undone: self.edits.split_off(self.holds), file: self.file.take() }
    }

    /// As it was before that. The edits since then must have been taken back.
    pub fn back(&mut self, kept: Aside) {
        self.edits.truncate(kept.from);
        self.edits.extend(kept.undone);
        self.file = kept.file;
    }

    /// Adds an edit that is about to be done, and forgets those that were taken back. Nothing
    /// has changed when that fails.
    pub fn add(&mut self, change: Change) -> std::io::Result<()> {
        self.write(&record(EDIT, &change.bytes()))?;
        self.edits.truncate(self.holds);
        self.edits.push(change);
        self.holds += 1;
        Ok(())
    }

    /// Notes that so many hold from now on. Nothing has changed when that fails.
    pub fn hold(&mut self, count: usize) -> std::io::Result<()> {
        self.write(&record(HOLDS, &(count as u32).to_le_bytes()))?;
        self.holds = count;
        Ok(())
    }

    /// Writes this behind what was written well before.
    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let mut to = OpenOptions::new().create(true).truncate(false).write(true).open(file)?;
        let (new, from) = (self.end == 0, self.end.max(HEAD));
        let mut put = || {
            if new {
                // Also when it held edits of another mesh.
                to.set_len(0)?;
                to.write_all(MAGIC)?;
                to.write_all(&self.mesh.to_le_bytes())?;
            }
            to.set_len(from)?;
            to.seek(SeekFrom::Start(from))?;
            to.write_all(data)?;
            to.sync_data()
        };
        if let Err(e) = put() {
            // Or it could count after all when it is read again.
            let _half = to.set_len(from);
            return Err(e);
        }
        self.end = from + data.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str, gone: &[u32]) -> Change {
        Change { name: name.into(), gone: gone.to_vec(), corners: vec![[1, 2, 3, 4]], triangles: vec![[0, 1, 10]], moved: vec![(3, [9, 8, 7, 6])] }
    }

    #[test]
    fn no_few_bytes_ask_for_all_the_memory() {
        let good = Change { gone: vec![1, 2, 3, 9], ..change("One", &[]) }.bytes();
        assert!(Change::read(&good, 20).is_some() && Change::read(&good, 9).is_none());
        // The first of the runs, 1 to 3, comes after the name and how many runs there are.
        let at = good.windows(8).position(|w| w == [1, 0, 0, 0, 3, 0, 0, 0]).unwrap();
        for run in [[0, u32::MAX], [0, 20], [u32::MAX, 2]] {
            let mut bad = good.clone();
            bad[at..at + 8].copy_from_slice(&run.map(u32::to_le_bytes).concat());
            assert!(Change::read(&bad, 20).is_none(), "{run:?}");
        }
    }

    #[test]
    fn comes_back_as_it_was_written() {
        let dir = std::env::temp_dir().join(format!("einstar-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let load = |mesh| History::load(&dir, mesh, 10, 20).unwrap();
        assert_eq!(load(5).1, 0);
        let mut h = History::new(&dir, 5);
        let all = [change("One", &[1, 2, 3, 9]), change("Two", &[]), change("Three", &[20])];
        all.iter().for_each(|c| h.add(c.clone()).unwrap());
        let (read, holds) = load(5);
        assert_eq!((&read.edits[..], holds), (&all[..], 3));
        // Another mesh has none.
        assert_eq!((load(6).0.edits.len(), load(6).1), (0, 0));
        // Two taken back, one done again, then a new one in place of the last.
        h.hold(1).unwrap();
        assert_eq!((load(5).0.edits.len(), load(5).1), (3, 1));
        h.hold(2).unwrap();
        h.add(change("Four", &[7])).unwrap();
        let names = |h: &History| h.edits.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!((names(&load(5).0), load(5).1), (vec!["One".to_string(), "Two".into(), "Four".into()], 3));
        // Cut off anywhere, it is as it was after one of the steps, and never an earlier one
        // than with less of it.
        let whole = std::fs::read(dir.join(FILE)).unwrap();
        let steps = [(0, 0), (1, 1), (2, 2), (3, 3), (3, 1), (3, 2)];
        let mut reached = 0;
        for end in 0..=whole.len() {
            std::fs::write(dir.join(FILE), &whole[..end]).unwrap();
            let (read, holds) = load(5);
            if names(&read) == ["One", "Two", "Four"] {
                assert!(end == whole.len() && holds == 3);
                reached += 1;
                continue;
            }
            assert!(read.edits == all[..read.edits.len()]);
            let now = (read.edits.len(), holds);
            reached += usize::from(steps[reached] != now);
            assert_eq!(steps[reached], now);
        }
        assert_eq!(reached, steps.len());
        // So does what was there before a byte that is wrong.
        let mut wrong = whole.clone();
        let middle = HEAD as usize + 20 + all[0].bytes().len() + 30;
        wrong[middle] ^= 1;
        std::fs::write(dir.join(FILE), wrong).unwrap();
        assert_eq!(load(5).1, 1);
        // What comes after a write that was cut off counts.
        for cut in [whole.len() - 1, whole.len() - 40] {
            std::fs::write(dir.join(FILE), &whole[..cut]).unwrap();
            let (mut h, holds) = load(5);
            h.holds = holds;
            h.hold(0).unwrap();
            assert_eq!((load(5).0.edits.len(), load(5).1), (3, 0));
            h.hold(1).unwrap();
            h.add(change("Six", &[8])).unwrap();
            assert_eq!((names(&load(5).0), load(5).1), (vec!["One".to_string(), "Six".into()], 2));
        }
        // An edit that cannot be written leaves those that were taken back.
        let (mut h, holds) = load(5);
        h.holds = holds;
        h.hold(1).unwrap();
        let lock = |on: bool| { let mut p = std::fs::metadata(dir.join(FILE)).unwrap().permissions(); p.set_readonly(on); std::fs::set_permissions(dir.join(FILE), p).unwrap() };
        lock(true);
        assert!(h.add(change("Seven", &[1])).is_err() && h.hold(2).is_err());
        lock(false);
        h.hold(2).unwrap();
        assert_eq!((names(&h), names(&load(5).0), load(5).1), (vec!["One".to_string(), "Six".into()], vec!["One".to_string(), "Six".into()], 2));
        // Taking back everything and going on starts afresh.
        std::fs::write(dir.join(FILE), &whole).unwrap();
        let (mut h, _) = load(5);
        h.hold(0).unwrap();
        h.add(change("Five", &[0])).unwrap();
        assert_eq!((names(&load(5).0), load(5).1), (vec!["Five".to_string()], 1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn edits_that_reach_beyond_the_mesh_do_not_count() {
        let fits = |c: Change| c.fits(&mut 10, &mut 20);
        assert!(fits(change("", &[19])) && !fits(change("", &[20])) && !fits(change("", &[3, 3])));
        assert!(!fits(Change { triangles: vec![[0, 1, 11]], ..change("", &[]) }));
        assert!(!fits(Change { moved: vec![(10, [0; 4])], ..change("", &[]) }));
    }
}
