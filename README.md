# Einstar Scan

A program for the Shining3D Einstar handheld 3D scanner. It replaces Shining3D's own program,
EXStar: it runs the scanner, builds the model while you scan, and cleans up and saves the result.
"Einstar Scan" is a working title.

This is an independent project. It is not made, supported or approved by Shining3D, and it is not
part of SolidCraft, although its window is built from SolidCraft's open-source parts.

Version: see [CHANGELOG.md](CHANGELOG.md), or run `einstar-probe --version`.

## What it can do

- **Scan.** Live pictures and depth, and a 3D model that grows as you move. The buttons and the light on
  the scanner work, too. Start, pause and go on, also with a saved scan.
- **Guide you** without looking at the screen: short sounds and the scanner's light tell when it is lost, too
  near or too far. Put the scanner down and the scan waits. When you ask, the model shows where another pass would
  help.
- **Keep its place.** It follows the shape of the object, and round stickers or printed numbered tags where
  shape is not enough. It can print the tags itself; a ready sheet is [docs/tags-20mm.pdf](docs/tags-20mm.pdf).
- **Improve.** Refine finds better places for all frames together and builds the model again, with
  finer or coarser detail if you like. The last frames can be taken back.
- **Scan both sides.** Scan an object, turn it over, scan it again, and make one scan of the two, without the
  table. It finds how they fit by tags or stickers on the object, or by its shape.
  When it is not sure, it asks: choose one of the ways it found, or press the same places on both.
- **Clean up.** Hide the table, cut parts away, measure.
- **Make a mesh** of the points that were scanned, with the detail you want, holes closed or not, smoothed or not,
  with fewer triangles, or closed for 3D printing.
- **Save** as PLY, STL, OBJ, ASC (plain points), GLB (with the colour photos on the surface) or 3MF (for printing).
- **EXStar projects.** Open their frames as a scan, show the model EXStar made, or save a scan as a new
  EXStar project.
- **Calibration.** Check it with ordinary pictures, or make a new one with the scanner's board or a
  printed sheet.
- **Ask the assistant** (its panel in the window is not in yet; the program's side is). Write to an AI agent in the window, such as Claude Code, and it does the work in the
  program while you hold the scanner. It needs the agent installed and signed in on this computer, or an API key
  of your own from Anthropic.
- **Work with AI agents.** Everything above can also be done by an agent or a script from outside; see
  [docs/agents.md](docs/agents.md).

## What you need

- Windows. It has only been used on Windows 11.
- A graphics card with Vulkan. It has only been tried on an NVIDIA card. Without one, scans cannot be made
  or refined.
- [Rust](https://rustup.rs), 1.98 or newer, to build it.
- For scanning: an Einstar, with the WinUSB driver (next section). Saved scans open without a scanner.

## The driver, once

Windows has to use its general USB driver, WinUSB, for the scanner. [Zadig](https://zadig.akeo.ie) sets
that up:

1. Close EXStar, plug the scanner in and start Zadig.
2. Options > List All Devices, then choose `SHINING-CAM` (USB ID `3267 0003`). Make sure it is this one:
   another device would stop working.
3. Choose `WinUSB` on the right and press Replace Driver.

`einstar-probe` without any options lists the scanner and the driver it uses.

EXStar brings a driver of its own, so expect it not to find the scanner while WinUSB is chosen. To go back:
Device Manager, the scanner, Update driver, Browse my computer, Let me pick from a list, and choose
Shining3D's driver.

## Build and start

```powershell
cargo build --release
```

The program is then `target/release/einstar-probe.exe`. Start it in the folder where your scans
should go, or say where with `--scans`:

| Command | Does |
|---|---|
| `einstar-probe --app` | Opens the program in its own window |
| `einstar-probe --live` | The same as a page in the browser, at http://127.0.0.1:8317 |
| `einstar-probe --call state.read` | Runs one command in the program that is already running, and prints the answer |
| `einstar-probe --mcp` | Lets an AI agent use the program that is already running |
| `einstar-probe --commands` | Lists all commands with their parameters |

The page is also there while the window is open. It can be reached from this computer only. A wrong
option prints all there are; they are explained at the top of
[main.rs](crates/einstar-probe/src/main.rs).

To scan: press Start, hold the scanner 30 to 50 cm from the object, press Scan and move slowly around it.
Do not look into the scanner while its lights are on.

## Your scans

Every scan is saved while you make it, in a folder of its own in `scans`, named by date and time:

- `frames.bin` holds all depth pictures. Scanning only adds to it. Taking frames back leaves them out of the
  model from then on.
- `scan.json` holds what was decided afterwards: better places, cuts, holes, frames taken back.
- `mesh.bin` is the mesh last made of it. It can be made again at any time, and a copy of a scan starts without.

Calibrations made here are files in the same folder (`calibration-....json`), and so is the choice of sounds
(`sounds.json`). Models saved without a file name
go into `exports` beside it. `assistant.json` holds what you chose for the assistant; conversations are not
kept by this program, and an API key is not in it but in the Windows Credential Manager. `program.log` says when the program started and ended. No command deletes a scan. Git leaves out `scans`, `captures` and `target`.

## What it does to the scanner

- It only changes settings that are gone when the scanner is unplugged: lights, exposure, cameras on
  and off.
- It reads the scanner's calibration and never writes to it. Nor does it write the scanner's memory or
  firmware, or restart it. A calibration made here stays on the computer, and you can always go back to the
  scanner's own.
- The lights go on only when you start, scan or calibrate, or an agent does it for you, and stay on only while the window or page is open
  or an agent is at work. They go off on Stop, when the program ends, and when pictures stop coming. If the
  program cannot confirm that they are off, it says so and keeps trying while it runs. Unplugging the
  scanner always turns them off.
- `--capture` takes a few pictures without a window, and turns the lights off again by itself.

## Not done yet

- Solid models with exact faces (STEP).
- An installer. The program has to be built.
- Linux and macOS are not tried.

## What is in this repository

| Folder | Holds |
|---|---|
| `crates/einstar-probe` | The program: scanner, depth, tracking, model, page, commands |
| `crates/einstar-app` | The window |
| `exstar-files` | Reads and writes EXStar projects; also usable alone. It describes the file format |
| `skills` | What an AI agent reads about scanning; also built into the program |
| `docs` | The page about agents, and the sheet of tags |
| `vendor/solidcraft` | Parts of SolidCraft, egui and winit |

Tests: `cargo test --release`. They need a graphics card, but no scanner. They take about 3 GB of its memory at most.
`EINSTAR_CARD_MB` sets that limit, also for `--track`, `--refine` and the viewer; at it the model gets coarser.

## Licences of what it builds on

- **SolidCraft** (window, theme, camera, how the assistant talks to agents), egui: MIT or Apache-2.0; winit: Apache-2.0. See
  [vendor/solidcraft/README.md](vendor/solidcraft/README.md) and its `NOTICE`. SolidCraft's themes come with it;
  the palettes some carry are by others, all named there. Its name (but for the theme "SolidCraft 95"), logo and
  icons are not covered and not used here.
- **libeinstar**: its notes on how the scanner talks over USB. BSD-3-Clause, see
  [LICENSE-libeinstar](crates/einstar-probe/LICENSE-libeinstar).
- **AprilTag**: the patterns of the numbered tags (family 36h11). BSD-2-Clause, see
  [LICENSE-apriltag](crates/einstar-probe/LICENSE-apriltag).
- **anthropic**: [Anthropic's own library](https://github.com/anthropics/anthropic-sdk-rust) for its API, a public beta.
  Apache-2.0.
- Other Rust packages are listed in `Cargo.lock`, each under its own licence.

This program itself is under MIT OR Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).

Einstar, EXStar and Shining3D are names of Shining 3D Tech Co., Ltd., used here only to say what the program
works with.
