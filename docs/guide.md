# Guide

What the [first page](../README.md) leaves out. Agents have [a page of their own](agents.md).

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

## Start and command line

Start `einstar-probe.exe` in the folder where your scans
should go, or say where with `--scans`:

| Command | Does |
|---|---|
| `einstar-probe --app` | Opens the program in its own window |
| `einstar-probe FILE.escan` | Opens a project that was saved as one file, in the window that is open already if there is one |
| `einstar-probe --file-type off` | Windows no longer opens such files with this program; `on` brings it back |
| `einstar-probe --live` | The same as a page in the browser, at http://127.0.0.1:8317 |
| `einstar-probe --call state.read` | Runs one command in the program that is already running, and prints the answer |
| `einstar-probe --mcp` | Lets an AI agent use the program that is already running |
| `einstar-probe --commands` | Lists all commands with their parameters |

The page is also there while the window is open. It can be reached from this computer only. A wrong
option prints all there are; they are explained at the top of
[main.rs](../crates/einstar-probe/src/main.rs).

## Your scans

Every scan is saved while you make it, in a folder of its own in `scans`, named by date and time:

- `frames.bin` holds all depth pictures. Scanning only adds to it. Taking frames back leaves them out of the
  model from then on.
- `scan.json` holds what was decided afterwards: better places, cuts, holes, frames taken back.
- `mesh.bin` is the mesh last made of it. It can be made again at any time, and a copy of a scan starts without.
- `picture.png` is the small picture on the start page. It comes back by itself when it is gone.

Calibrations made here are files in the same folder (`calibration-....json`), and so is the choice of sounds
(`sounds.json`). Models saved without a file name
go into `exports` beside it. `assistant.json` holds what you chose for the assistant; conversations are not
kept by this program, and an API key is not in it but in the Windows Credential Manager. `program.log` says when the program started and ended. Only Delete, which asks first, deletes a scan, and puts it into the Recycle Bin. Git leaves out `scans`, `captures` and `target`.

## A project as one file

File > Save project as… puts a whole project into one file with the ending `.escan`: all frames, cuts, meshes and edits, and
where each scan lies. A scan that is in no project is saved the same way. Open the file with File > Open a project file…, drop it on
the window, or double-click it. It is unpacked into `scans`, and work goes on there; the file stays as it is until you
save again. If the project is here already, you are asked whether to open that or a second one.

- Such a file is about as large as the scans in it.
- With colour on, it holds the photos taken while scanning, with whatever stood around the object. Think of that
  before you pass one on.
- It is an ordinary ZIP. [The page on the format](format.md) says what is in it.

When the window starts, it tells Windows to open `.escan` files with this program, for your user account only. To take
that back, switch it off in Preferences > Files. Do so, or run `einstar-probe --file-type off`, before you delete the program.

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

## Tests

`cargo test --release` runs them all. They need a graphics card, but no scanner. They take about 3 GB of its memory at most.
`EINSTAR_CARD_MB` sets that limit, also for `--track`, `--refine` and the viewer; at it the model gets coarser.

`tools/checks.ps1` runs those that need no graphics card.
