# The project file (`.escan`)

Einstar Scan can save a whole project, or a single scan, as one file. This page says what is in such a file, exactly enough to
read or write one with another program. It describes version 1 of the format.

The file is an ordinary ZIP archive. Give it the ending `.zip` and any program for ZIP files opens it. Everything except the
measurements themselves is JSON in UTF-8.

> A project file holds everything that was recorded: with colour on, that includes the photos the scanner took while
> scanning, with whatever stood around the object. Think of that before you pass one on. It holds no serial number of the
> scanner and no paths or names of the computer it was made on, apart from the names people gave their scans and projects.

## Layout

```
mimetype                        always first, not compressed
manifest.json                   what this file is
preview.png                     a small picture (may be missing)
project.json                    only for a project: names, order, and where each scan lies
scans/<folder>/title.json       what people call the scan (may be missing)
scans/<folder>/scan.json        what was decided about it: detail, cuts, better places for the frames
scans/<folder>/inspection.json  shapes and dimensions measured on the scan (may be missing)
scans/<folder>/mesh.bin         the finished mesh (may be missing)
scans/<folder>/edits.bin        the edits of that mesh, to undo them (may be missing)
scans/<folder>/picture.png      a small picture (may be missing)
scans/<folder>/frames.bin       every frame as it was scanned
```

- There is one folder below `scans/` for each scan, and at least one scan. Each must have its `frames.bin`.
- `<folder>` is a plain folder name as Windows allows it: none of `< > : " / \ | ? *`, no dot at the beginning, no dot or space at
  the end, none of the names Windows keeps for devices, none of the names of the files above, at most 150 characters. Two that differ only in large
  and small letters count as the same.
- `exports/` and `reports/` are kept free for finished models and reports. Nothing writes them yet.
- `manifest.json`, `project.json` and each `title.json` have up to 4 MB, `inspection.json` too, `scan.json` up to 32 MB. Einstar Scan refuses larger ones,
  and a `mesh.bin` or `edits.bin` of more than 64 MB that is packed to less than a hundredth, which no real one is.
- A reader leaves out entries it does not know. A writer that changes a file should keep them.

### ZIP

- Entries are stored (method 0) or compressed with Deflate (method 8). Einstar Scan stores `frames.bin` and the pictures, which are
  compressed in themselves, and compresses the rest. A reader has to take both for every entry except `mimetype`.
- Files over 4 GB use ZIP64. Nothing is encrypted, and the archive is in one part.
- Checksums are those of the ZIP (CRC-32). There are no others, so a file stays valid when somebody changes one of the JSON
  entries with a ZIP program.

### `mimetype`

Exactly these bytes, with no line end, stored and as the first entry, without an extra field:

```
application/x-escan-project
```

Files saved by Einstar Scan 0.6.7 and 0.6.8 have `application/x-einstar-scan-project` here.

So the text stands at byte 38 of the file, and it can be recognised without looking at its name. Einstar Scan itself goes by
`manifest.json` and opens a file without `mimetype`, too.

## `manifest.json`

```json
{
  "format": "escan-project",
  "version": 1,
  "needs": 1,
  "id": "3f0c5b1e9a7d42468c1b2f6e0d9a7753",
  "program": "Einstar Scan 0.6.6",
  "made": "2027-01-02T01:11:06Z",
  "kind": "project",
  "title": "Bike frame",
  "open": "2027-01-02 10-20-00",
  "scans": [
    { "folder": "2027-01-02 10-00-00", "title": "Left side", "bytes": 443717523, "mesh": 4100218,
      "parts": ["title.json", "scan.json", "mesh.bin", "picture.png", "frames.bin"] },
    { "folder": "2027-01-02 10-20-00", "title": null, "bytes": 548540811, "mesh": null,
      "parts": ["scan.json", "frames.bin"] }
  ]
}
```

| Name | Meaning |
|---|---|
| `format` | `escan-project`. Version 1 has a second spelling, `einstar-scan-project`, which Einstar Scan 0.6.7 and 0.6.8 wrote: read both, write the first |
| `version` | The version of this format that it was written in |
| `needs` | The oldest version a reader has to know to read it |
| `id` | Another one for each file that is saved; any text of up to 100 characters |
| `program`, `made` | What wrote it, and when, in UTC |
| `device` | What took the scans, as a name for people, without a serial number. Einstar Scan does not write it yet; missing means not known |
| `kind` | `project`, or `scan` for one that is in no project |
| `title` | What people call it. For a project, the one in `project.json` counts if there is one |
| `open` | The folder of the scan that was open last |
| `scans` | The scans, in the order of the project, with the sizes of `frames.bin` and `mesh.bin` in bytes. `parts` names all that is in the folder of the scan; when one of them, or a `mesh.bin` with a size here, is not in the file, Einstar Scan does not open it. Whoever takes an entry out also takes its name out here |

`format`, `version`, `needs` and `scans` with each `folder` are needed; the rest may be missing.

**Versions.** When something is added that older programs can leave out, `version` goes up and `needs` stays. When older programs would
misread a file, `needs` goes up, too. A reader that knows version *n* opens every file with `needs` up to *n* and refuses the others.

**The `id`.** Einstar Scan remembers the ids of the files a project was saved to or opened from. When one of them is opened again, it
shows the project that is already there instead of unpacking a second copy. So a program that changes a file has to give it a new `id`. Without
an `id`, every opening makes another copy.

## `project.json`

Only in the file of a project; without it, a file with one scan opens as a scan in no project.

```json
{
  "title": "Bike frame",
  "scans": [
    { "folder": "2027-01-02 10-00-00", "place": { "pose": [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0], "how": "first", "to": null, "overlap": 1.0, "apart_mm": 0.0, "seen": [[0, [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]]] } },
    { "folder": "2027-01-02 10-20-00" }
  ],
  "hidden": ["2027-01-02 10-20-00"]
}
```

- `scans` gives their order. A scan that is not named here belongs to the project all the same and comes last.
- `place` says where a scan lies in the project; without it, or null, the scan was not put in place yet.
  - `pose` goes from the scan's own space, in which its frames are, to that of the project (see [Poses](#poses)).
  - `how`: `tags`, `stickers`, `shape`, `chosen` by a person, `exstar`, or `first` for the scan the others were put against.
  - `to`: the folder of the scan it was put against; `overlap`: the share of the surfaces that lies together, 0 to 1; `apart_mm`: how far
    they are from each other there; `say`: the same in words for people, or null. Only `pose`, `how` and `seen` are needed.
  - `seen`: for up to 16 frames, the number and the pose each had when `pose` was found. Refining a scan can move its own space.
    The place that holds now is `pose` after the inverse of what has moved those frames since.
- `hidden`: folders of scans that are not shown beside the open one.

## `title.json`

`{ "title": "Left side" }`: up to 100 characters.

## `scan.json`

| Name | Meaning |
|---|---|
| `spacing_mm` | Distance between the points the model was last built with, or null |
| `wanted_mm`, `further` | The finer distance that was wanted when memory was short, and whether frames came since; or null |
| `range_mm` | Nearest and farthest distance from the scanner that is used |
| `markers` | The kinds of stickers and tags that were looked for, such as `tags-20` |
| `level` | Pose from the scan's own space to the one in which the table is level and at height 0, or null |
| `table` | Whether there is a table |
| `poses` | By frame, a better pose than the one in `frames.bin`, or null for a frame that is not used. It may be shorter than there are frames: for the rest the pose in `frames.bin` counts |
| `dropped` | Numbers of the frames that were taken back |
| `finish` | What is left out of the model: `no_table`, `holes` (`keep`, `small`, `all`), `points`, and `cuts`; and in `placing` where a person has put the scan |

Each of `cuts` takes points away. One with `view` and `outline` takes all that lies inside an outline: `view` has 16 numbers, a matrix column by column
from the levelled space to the picture, and `outline` the corners in that picture. One with `pieces` takes small pieces that lie apart; what is in it may still change.

`placing` is missing or null when nobody has moved the scan. Otherwise `steps` has the moves in turn, each with `what` was done and `place`, a pose from the
levelled space to where the scan was after that step. The first `holds` of them count, and the others were taken back. So the scan is shown at the `place` of step
number `holds`, or at `from` if `holds` is 0. `cuts`, `level` and `poses` stay as they are when a scan is moved.

Frames count from 0, in the order of `frames.bin`. Only `poses` and `dropped` are needed.

## `frames.bin`

All numbers are little-endian. The file begins with the 8 bytes `EINFRM01`. Then there is one block for each frame:

| Bytes | Content |
|---|---|
| 4 | `FRAM` |
| 4 | Length of the JSON, unsigned |
| that many | The JSON |
| `parts[0]` | The depth image |
| `parts[1]` | The colour picture, or nothing |

```json
{
  "id": 349, "run": 0,
  "pose": [1, 0, 0, 0, 1, 0, 0, 0, 1, 1976.33, 2047.79, 1718.25],
  "lens": [580.07, 232.27, 290.08],
  "camera": { "lens": [1149.56, 1149.52, 639.43, 501.24], "distortion": [-0.157, 0.193, 0.00056, 0.0000386, -0.035], "place": [0.995, 0.001, 0.101, -0.001, 1.0, -0.0004, -0.101, 0.0003, 0.995, -122.07, 0.14, 12.25] },
  "size": [720, 576], "color_bytes": 983040, "parts": [155358, 443235]
}
```

- `run` goes up when a scan started over by itself. Only the frames with the same `run` as the last one belong to the model.
- `pose`: where the scanner was, from the depth camera's space to the scan's own; null when the frame could not be joined.
- `lens`: of the depth image, the focal length and the middle (x, y), in pixels. `size`: its width and height.
- Go by `size`, as other scanners have other sizes. For colour, accept only the size you know: there is one in version 1, 1280 x 1024, and a
  later version can add `color_size` for others.
- `camera`: the colour camera at its full size of 1280 x 1024: focal lengths and middle (fx, fy, cx, cy), the distortion (k1, k2, p1, p2, k3),
  and `place`, from the depth camera's space to the colour camera's. A picture of half that size has fx / 2, fy / 2, (cx - 0.5) / 2 and (cy - 0.5) / 2.
- `color_bytes`: how many bytes the colour picture has when it is unpacked, or null without one.

**Depth**: 16-bit unsigned numbers, row by row, in tenths of a millimetre along the camera's axis; 0 where nothing was measured. To pack them, each
is replaced by its difference to the one before (modulo 65536; the first to 0), then the low bytes of all come first and the high bytes of all
after them, and that is compressed with raw Deflate.

**Colour**: red, green and blue in 8 bits each, row by row. Each byte is replaced by its difference to the one three bytes before (modulo 256), then
raw Deflate.

A block that is cut short at the end, as after a power cut, is left out. Where a block is damaged, a reader looks for the next `FRAM`
and counts the damaged one as a frame that is not used.

## `inspection.json`

The shapes that were fitted to the scan (`shapes`) and the dimensions between them (`dimensions`), with `"format": 1`. It is the
program's own working file, and what stands in it may grow. A writer leaves it out, and a reader may pass over it.

## `mesh.bin` and `edits.bin`

They begin with `EINMESH1` and `EINEDIT1` and are the program's own working files: their layout may change with a new mark at
the beginning, and a program that does not know it leaves them out. To pass a mesh on, save it as STL, OBJ, GLB or 3MF. A writer
leaves both out; the mesh can be made again from the frames at any time.

## Poses

A pose is 12 numbers: a rotation matrix row by row, then a shift in millimetres. A point *p* goes to *R p + t*.

## Reading one safely

Files come from other people. Never use the name of an entry as a path: look for the entries above, check `<folder>`, and choose the place
yourself. The same goes for the folders named in `project.json`. Check the sizes against the free room before unpacking. Einstar Scan does all
this, unpacks into a hidden folder and gives it its name only when all of it is there and every checksum is right.

## An example

With Python and nothing else, the titles and the number of frames of each scan:

```python
import json, struct, sys, zipfile

with zipfile.ZipFile(sys.argv[1]) as z:
    about = json.loads(z.read("manifest.json"))
    if about["format"] not in ("escan-project", "einstar-scan-project") or about["needs"] > 1:
        sys.exit("not a project file this can read")
    print(about.get("title", "No title"))
    for scan in about["scans"]:
        frames = 0
        with z.open(f"scans/{scan['folder']}/frames.bin") as f:
            assert f.read(8) == b"EINFRM01"
            while (start := f.read(8))[:4] == b"FRAM":
                head = json.loads(f.read(struct.unpack("<I", start[4:])[0]))
                f.seek(sum(head["parts"]), 1)
                frames += 1
        print(" ", scan.get("title") or scan["folder"], frames, "frames")
```
