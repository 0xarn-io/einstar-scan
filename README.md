<p align="center">
  <img src="docs/pictures/icon.png" width="96" height="96" alt="Einstar Scan" />
</p>

<h1 align="center">Einstar Scan</h1>

<p align="center">
  <strong>A 3D scanning program for the Einstar handheld scanner, for you and for AI agents.</strong>
</p>

<p align="center">
  <a href="#get-it">Get it</a> ·
  <a href="#scan-in-five-steps">Scan in five steps</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="docs/agents.md">Agents</a> ·
  <a href="docs/roadmap.md">What comes next</a> ·
  <a href="CHANGELOG.md">Changes</a>
</p>

![Processing: the mesh of a scanned bracket](docs/pictures/processing.png)

Einstar Scan runs the Shining3D Einstar, builds the model while you scan, and takes it from there to a clean mesh, to
measures, and to a file for a 3D printer or CAD. It does not need Shining3D's own program, EXStar, but opens and writes
its projects.

> This is an independent project. It is not made, supported or approved by Shining3D, and it is not part of
> SolidCraft, although its window is built from SolidCraft's open-source parts. "Einstar Scan" is a working title.
>
> It is young and changes every day. What is rough or missing is [listed below](#what-is-rough).

## What it can do

The window has three workspaces, one for each part of the work. What you need in each is in panels that you can dock,
float, join as tabs or fold.

### Scanning

![Scanning: live pictures on the right, the model growing in the middle](docs/pictures/scanning.png)

- **Watch it grow.** Live pictures, depth and a 3D model that grows as you move. The scanner's own buttons and light
  work, too. Pause and go on whenever you like, also with a scan from another day.
- **A coach.** Short sounds, the scanner's light and a line on the screen say when it is lost, too near or too far,
  or sees a side too flat to measure. Put the scanner down and the scan waits. The model shows orange what was seen too
  little, and striped red where a side is still missing. Find Gaps marks what was missed and says where to go over it again.
- **Markers where shape is not enough.** Round stickers, or numbered tags that the program prints itself
  ([a ready sheet](docs/tags-20mm.pdf)).
- **Calibration.** Check the scanner with ordinary pictures, or make a new calibration with its board or a printed sheet.

### Processing

- **Finish** goes from the scan to a finished mesh in one press and shows each step. Or take the steps yourself:
- **Points.** Refine finds better places for all frames together. Hide the table, cut with a lasso, rectangle, circle
  or polygon, keep only what is in a box, paint scraps away with a brush, and delete small loose pieces and noise.
- **Position.** Centre the scan, turn it, set the zero point, and say which face is the bottom or the front, before it goes
  to CAD.
- **Three types of mesh.** Open, as it was scanned; open and cleaned, with small holes filled and loose bits gone; or
  watertight, one closed surface for printing.
- **Mesh tools**, each with a small card of its own. Remove loose bits, and repair all problems in one step. Choose by painting,
  drawing around or by area, then delete, or erase and fill. Smooth, flatten, sharpen edges, more or fewer triangles, scale, a
  wall for an open surface, hollow for a closed one.
- **Ready to print.** The tab DFM makes one closed body of the mesh and checks it for filament, resin or powder: walls that
  are too thin, something flat to stand on, and how much was filled in, not scanned. Show Walls colours the mesh by how thick it is, and
  Cut Flat cuts it along a plane and closes it there.
- **Save** as STL, 3MF with colours, OBJ, PLY, GLB with the colour photos on the surface, or plain points. Or press Open in
  SolidCraft to go on in CAD, if you have it.
- **Pack for an Agent** makes a folder that an AI agent without this program understands: a light mesh, measured shapes,
  cross-sections, views and photos, with a text that explains them.

![DFM: the bracket was made printable, and the card says what was found](docs/pictures/dfm.png)

### Inspection

![Inspection: the scan in colours, by how far it is from the model it was made from](docs/pictures/inspection.png)

- **Compare with a model** of how the thing should be: STL, OBJ, PLY or 3MF, and with SolidCraft installed also STEP and
  SolidCraft's designs. Colours show how far off each place is, and a PDF report lists the worst places.
- **Features and dimensions.** Find All looks for flat faces, holes and round posts by itself. Or choose plane, cylinder, sphere
  or cone and press that place on the model. Dimensions between them have a tolerance and say right, wrong, or too close
  for this scanner to tell.
- **Datums.** Choose up to three of those shapes as A, B and C of a drawing. The scan is then lined up by them, or a STEP file
  is laid on them, so that the colours show what is off as seen from there.
- **Measure** between two points, or cut across the model and save the outline as DXF. Look Inside hides half of the model
  to show what is in it. A report card says what was covered, where gaps are and how far the scan can be trusted.

### Projects

Put several scans together in one project, like the parts of an assembly. Put in Place lays each of them where it belongs,
by numbered tags, by stickers or by its surfaces, and shows them together. Fit All Together lays them on each other at once, so
that small errors do not add up, and Make One Scan makes one scan of them all, such as of the two sides of an object.
Projects stay open as tabs at the top. EXStar's projects open as scans, and a scan can be saved as a new EXStar project.
A whole project also fits into one file (`.escan`), to open on another computer, and [its format](docs/format.md) is written
down for other programs.

### The assistant, and other agents

![The assistant: told to make the scan watertight, an agent does it and says what came out](docs/pictures/assistant.png)

What the buttons do, an AI agent can do too, while you hold the scanner and watch: there are 144 commands for it. Write to
one in the Assistant panel (Claude Code or another agent, under your own sign-in, or an API key of your own), or connect
one over MCP or from a script. In the panel, its commands here ask you before the lights go on, before a file is written and
before anything is replaced, unless you choose otherwise. [docs/agents.md](docs/agents.md) says how to set one up, what it
has to ask first and what it can never do.

And it can look the way you like: 27 themes, dark and light, or your own.

The scan in these pictures is [made up](docs/pictures/README.md), and a small script stands in for the AI.

Ctrl+K finds every button, setting and command by a few words, such as "hole" or "stl".

## Get it

You need Windows 11 and a separate graphics card with Vulkan; graphics built into the processor are not enough, and only
NVIDIA has been tried. To scan you need an Einstar. Saved scans open without it.

1. Download the zip from the newest of the [releases](../../releases) and unzip it into a folder of its own.
2. Open `Start Einstar Scan.cmd`. The program is not signed, so Windows may ask before it runs.
3. Once only: give the scanner Windows' general USB driver, WinUSB. [The guide](docs/guide.md#the-driver-once) says how,
   and how to go back to EXStar.

**No scanner?** Take the zip whose name ends in `try-without-a-scanner` instead. It is the same program with a recording of a
made-up part, and [you scan that](docs/guide.md#try-it-without-a-scanner) as if a scanner were connected.

To build it yourself, install [Rust](https://rustup.rs) 1.98 or newer, run `cargo build --release`, and start
`target/release/einstar-probe.exe --app`.

## Scan in five steps

1. **Prepare.** Put the object on a table with some pattern, or with a few things around it. Round or flat objects need
   stickers or [printed tags](docs/tags-20mm.pdf), and nobody may move those during the scan.
2. **Start.** Press New scan, then Start. The lights go on: do not look into the scanner. Hold it 30 to 50 cm from the
   object.
3. **Scan.** Press Scan and move slowly around the object, about a hand's width a second. Keep some of what is already
   scanned in view. If the scanner is lost, go back to a place it has seen and hold still.
4. **Finish.** Pause. Find Gaps shows where another pass would help. Then press Stop, which switches the lights off.
5. **Save.** Choose Processing with the large button at the left of the toolbar. Cut away what you
   do not want, press Finish, and then Save.

Every scan is saved while you make it. [The guide](docs/guide.md) takes you through all of this slowly, from plugging in
the scanner to a file for the printer or for CAD.

## What is rough

- **Accuracy.** A handheld scanner like this is good to about 0.1 mm at best. Nothing here is a certified measurement.
- **Graphics cards** of other makers than NVIDIA are not tried. Where the card has little free memory, the model gets coarser.
  Large things need a coarser detail from the start.
- **Cuts** can be undone, but not redone. A scan saved for EXStar does not take its cuts along.
- **Made printable** does not mean as designed. What was not scanned is filled in, and a hole that was seen badly can come out
  closed.
- **Stickers and tags** are found with the colour light off, too, but fewer and less exactly.
- **A phone or tracker on the scanner** can help to find the place again after it was lost. This is off at first, and nobody has
  tried it with a real one yet: [docs/addon.md](docs/addon.md).
- **STEP** files can be compared with, but not made: a scan does not become a solid with exact faces here.
- **Setting up** the driver is done by hand. There is no installer.
- **Agents.** Of those the panel knows, only Claude Code has been tried.
- Linux and macOS are not tried.

What is being worked on is in [docs/roadmap.md](docs/roadmap.md), and what changed in each version in
[CHANGELOG.md](CHANGELOG.md).

## What is in this repository

| Folder | Holds |
|---|---|
| `crates/einstar-probe` | The program: scanner, depth, tracking, model, page, commands |
| `crates/einstar-app` | The window |
| `exstar-files` | Reads and writes EXStar projects; also usable alone. It describes the file format |
| `skills` | What an AI agent reads about scanning; also built into the program |
| `docs` | The guide, the page about agents, the roadmap, the sheet of tags, and the pictures |
| `tools` | Makes the releases and runs the checks |
| `vendor/solidcraft` | Parts of SolidCraft, egui and winit |

How the work is done is in [CONTRIBUTING.md](CONTRIBUTING.md), and what to know about safety and keys in
[SECURITY.md](SECURITY.md).

## What it is built on

- **[SolidCraft](https://github.com/tangency-labs/solidcraft)**: the window, themes, camera, the assistant's card and how
  it talks to agents. MIT or Apache-2.0. The way holes in a mesh get their first triangles is done as in its solidcore
  (parts Copyright (c) 2020-2026 NVIDIA CORPORATION & AFFILIATES, Apache-2.0).
- **[egui](https://github.com/emilk/egui)** (MIT or Apache-2.0) and **[winit](https://github.com/rust-windowing/winit)**
  (Apache-2.0), with SolidCraft's fixes.
- **[libeinstar](https://github.com/hardparking/libeinstar)**: its notes on how the scanner talks over USB. BSD-3-Clause.
- **AprilTag**: the patterns of the numbered tags. BSD-2-Clause.
- **[anthropic](https://github.com/anthropics/anthropic-sdk-rust)**: Anthropic's own library for its API. Apache-2.0.

[NOTICE](NOTICE) names all parts by others and where their licences are. Each release brings the full texts.

## Licence

MIT OR Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). The parts by others keep
their own licences, see [NOTICE](NOTICE).

Einstar, EXStar and Shining3D are names of Shining 3D Tech Co., Ltd., used here only to say what the program works with.
