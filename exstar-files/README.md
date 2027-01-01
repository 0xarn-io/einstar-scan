# exstar-files

Opens scans saved by EXStar 1.2.2 for the Einstar, without EXStar, and writes new ones. What
is there is only read: it refuses to write into a folder with a scan, or below one, or over
an existing file.

```
cargo build --release
exstar-files info  <file>                     what is in it, as JSON
exstar-files mesh  <file> <out.ply>           EXStar's mesh; the scans of a group joined
exstar-files frame <file> <number> <folder>   one depth image as points, and its picture
```

`<file>` is any file of a scan, or a group (`.sln_E10_ir`) for `info` and `mesh`. As a library:
`Group::open`, `Project::open`, then `frames()` and `model()`.

`<number>` counts the stored frames from 0. It is not EXStar's own number, which starts at 1
and is sometimes given to two frames in a row.

`write::Writer` makes a new project in a new folder: `create`, `add` for every frame,
`finish`. EXStar opens them and makes the finished mesh from them: two were tried on 31
December 2026, one with colour (103 frames) and one without (713), both with an empty
`SERIALCODE`.

Written again from what was read, the start, the frames, the cloud and the calibration of the
98 real scans come out byte for byte the same, except for what this list leaves out:

- the finished mesh (`.data_tb`), as its end is not understood. EXStar makes it from the frames
  ("generate point cloud"), and real scans lie there without it until then;
- `SERIALCODE`, the same 46 characters in all scans of one scanner. It stays empty;
- points found in the pictures (section 4), the project's own list of stickers, and one small
  number per camera in `.data_cm`, which is 0 instead.

This folder has its own workspace, so building the main tool does not touch it. Its licence is the
same: MIT OR Apache-2.0. It is not made or supported by Shining3D; EXStar is a name of theirs.

## File layouts

Worked out from 98 saved scans. All numbers are little-endian, lengths are in mm.

| File | Holds |
|---|---|
| `.sln_E10_ir` | XML: the scans of a group and how each is placed |
| `.ir_E10_prj` | XML: settings of one scan |
| `.data_base` | every depth image with the scanner's place, stickers and colour pictures |
| `.data_tb` | the finished mesh |
| `.data_cm` | calibration |
| `.data_fusion` | the coarse point cloud shown while scanning |

**Group.** Per `<project>`: `<path>`, and `<rt>` with `rot00`..`rot22` and `tran00`..`tran02`.
A point of the scan goes to `rot * p + tran` in the group.

**`.data_base`.** Made of blocks: `BLOCK`, one byte for the kind, two zeros, the length as u64,
a checksum as u64 (CRC-32 of everything from `0x20` on), two u64 that go with the kind, a zero.
EXStar changes masks and places afterwards without renewing the checksum: in its own scans most
of those of frames no longer fit.

The block at 0 (kind 1) has nine section offsets at `0x29`, the time the scan began as text,
the number of frames as u64 at `0xCC`, and the stickers of the whole scan if there are any,
118 bytes each.

The first frame (kind 4) is at `0xA00000`. Ten u64 section offsets follow at `0x29`; add `0x28` to each.
A section starts with a u32: 1 if it is there. If it is 0, the rest is **not cleared** and
may look like a count.

| Section | After the first u32 |
|---|---|
| 1 | stickers: u64 count, 118 bytes each, then 8 bytes. A sticker is position and direction from the scanner's view (6 f64), three f64 (1, then what look like the nominal and measured size), two i32 (its number in the scan or -1, and -1), 6 bytes, and its place in the left and right infrared pictures (4 f64) |
| 2 | the scanner's place: 9 f64 rotation, 3 f64 shift. **For row vectors:** `world = p * R + t` |
| 3 | colour picture, 1280 x 1024 JPEG with the lens distortion already taken out. Before it: u32 1280, 1024, 3, one byte, u32 length + 49, u32 3, `1.1`, u32 length; after it 36 bytes with the quality, 95. Only in scans with colour, and not in every frame |
| 4 | with texture tracking: u32 count, 3 f32 per point found in the picture, descriptors, sometimes a 640 x 512 f32 grey picture |
| 6 | u32 frame number, from 1; now and then two frames in a row have the same one |
| 9 | u32 640, u32 512, the lens (f64 fx, fy, cx, cy), u64 327680, 640 x 512 f32 depth, u64 0 (another list, always empty), u64 327680, 640 x 512 u8 mask |

The mask is 1 where the pixel was left out of the finished model, for example after the
background was deleted. The lens can be all zero; `.data_cm` then has it. "No depth" is 0.

The two counts before the mask matter: EXStar opens a scan without them, but crashes (error
0x12) when it makes the model.

**`.data_tb`.** A 16-byte start, the version `v2.1` or `v2.2`, one byte. Then positions,
normals and colours, each a u32 count and that many times 3 f32 (colours 0 to 1). Three
u32 zeros. A u64 count of extra values per point, each: u32 length and name, 8 bytes, u32
size and data, 12 bytes. Then a u32 count of triangles, four u32 zeros, 3 u32 per triangle,
and 54 bytes.

**`.data_cm`.** f64: `cx, cy, fx, fy` of the depth image at 1280 x 1024 (halve them). Then
three cameras, each: `fx, fy, cx, cy`, 6 values for distortion, 9 rotation, 3 shift; 12
values of a placement lie between the first and the second. The order is **colour, left
infrared, right infrared**. The five first values of distortion are those of OpenCV (k1 k2 p1
p2 k3), the sixth is not known. The placement is the colour camera seen from the depth image,
its rotation for row vectors; without colour it changes nothing. At the end f32: the focal
length, the distance between the infrared cameras, how much further right the middle of the
right view is; u32: the number of pixels with depth in all frames, 0, 640, 512, 320, 256.

The depth image is the left infrared view, straightened as OpenCV's `stereoRectify` does it.

**`.data_fusion`.** u32 frames, u32 points, u32 0, f32 (the largest value of the first
list). Four lists follow, each starting with the u32 number of points: one f32 per point, which grows with the number of frames that saw it; after
`ffffffff` and one byte, positions; directions; colours from 0 to 255, these with 3 f32 each.

Not known: the descriptors of section 4, and the 54 bytes at the end of the mesh: twice u32 1,
u32 11 and the same 11 bytes in every scan, then two lengths.
