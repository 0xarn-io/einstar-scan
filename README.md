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
  <a href="CHANGELOG.md">Changes</a>
</p>

![The window of Einstar Scan with a scanned object](docs/pictures/window.png)

Einstar Scan runs the Shining3D Einstar, builds the model while you scan, and cleans up, measures and saves the
result. It takes the place of Shining3D's own program, EXStar, and can open and write EXStar's projects.

> This is an independent project. It is not made, supported or approved by Shining3D, and it is not part of
> SolidCraft, although its window is built from SolidCraft's open-source parts. "Einstar Scan" is a working title.

## What it can do

- **Scan.** Live pictures and depth, and a 3D model that grows as you move. The buttons and the light on the scanner
  work, too. Start, pause and go on, also with a saved scan.
- **Guide you** without looking at the screen: short sounds and the scanner's light tell when it is lost, too near or
  too far. Put the scanner down and the scan waits. Find Gaps shows where another pass would help.
- **Keep its place.** It follows the shape of the object, and round stickers or printed numbered tags where shape is not
  enough. It can print the tags itself; a ready sheet is [docs/tags-20mm.pdf](docs/tags-20mm.pdf).
- **Improve.** Refine finds better places for all frames together and builds the model again, with finer or coarser
  detail if you like. The last frames can be taken back.
- **Scan both sides.** Scan an object, turn it over, scan it again, and make one scan of the two, without the table. When
  it is not sure how they fit, it asks.
- **Projects.** Put several scans together, like the components of an assembly. A project works on copies; your scans stay
  as they are.
- **Clean up.** Hide the table, cut parts away, measure.
- **Make a mesh** with the detail you want, holes closed or not, smoothed or not, with fewer triangles, or closed for 3D
  printing.
- **Save** as PLY, STL, OBJ, ASC (plain points), GLB (with the colour photos on the surface) or 3MF (for printing).
- **EXStar projects.** Open their frames as a scan, show the model EXStar made, or save a scan as a new project.
- **Calibrate.** Check the scanner with ordinary pictures, or make a new calibration with its board or a printed sheet.
- **Look the way you like.** 27 themes, dark and light.

What changed in each version is in [CHANGELOG.md](CHANGELOG.md).

## Get it

You need Windows 11 and a graphics card with Vulkan; only NVIDIA has been tried. Without one, scans cannot be made or
refined. For scanning you need an Einstar. Saved scans open without it.

1. Download the zip from the newest of the [releases](../../releases) and unzip it into a folder of its own.
2. Open `Start Einstar Scan.cmd`, or start `einstar-probe.exe --app`. The program is not signed, so Windows may ask
   before it runs.
3. Once only: give the scanner Windows' general USB driver, WinUSB. [The guide](docs/guide.md#the-driver-once) says how,
   and how to go back to EXStar.

To build it yourself, install [Rust](https://rustup.rs) 1.98 or newer and run `cargo build --release`. The program is
then `target/release/einstar-probe.exe`.

## Scan in five steps

1. **Prepare.** Put the object on a table with some pattern, or with a few things around it. Round or flat objects need
   stickers or [printed tags](docs/tags-20mm.pdf), and nobody may move those during the scan.
2. **Start.** Press Start. The lights go on: do not look into the scanner. Hold it 30 to 50 cm from the object.
3. **Scan.** Press Scan and move slowly around the object, about a hand's width a second. Keep some of what is already
   scanned in view. If the scanner is lost, go back to a place it has seen and hold still.
4. **Finish.** Pause. Find Gaps shows where another pass would help. Then press Stop, which switches the lights off.
5. **Save.** Choose Processing with the large button at the left of the toolbar. Under Points, press Refine,
   hide the table and cut away what you do not want. Under Mesh, press Make Mesh, then Save.

Every scan is saved while you make it. Delete asks first and moves a scan to the Recycle Bin. [The guide](docs/guide.md) has the details: your files,
what the program does to the scanner, and the command line.

## Agents and the assistant

Everything you can do with the buttons, an AI agent can do too, while you hold the scanner and watch. Connect Claude
Code, Codex or another agent over MCP, or use the program from a script. How that works, what an agent has to ask first
and what it can never do is in [docs/agents.md](docs/agents.md).

There is also an assistant inside the window: open its panel, choose the agent (Claude Code or another one on this
computer, under your own sign-in, or an API key of your own from Anthropic) and write to it. It works the program while
you hold the scanner, and asks you in its panel before the lights go on and before anything is replaced, unless you
choose "Do everything". Preferences, Assistant has its settings.

## Not done yet

- Solid models with exact faces (STEP).
- An installer.
- Linux and macOS are not tried.

## What is in this repository

| Folder | Holds |
|---|---|
| `crates/einstar-probe` | The program: scanner, depth, tracking, model, page, commands |
| `crates/einstar-app` | The window |
| `exstar-files` | Reads and writes EXStar projects; also usable alone. It describes the file format |
| `skills` | What an AI agent reads about scanning; also built into the program |
| `docs` | The guide, the page about agents, and the sheet of tags |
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
