# The pictures

They show the real program with a made-up scan, so nobody's room, things or scanner is in them. A test draws a bracket
on a table and works out what the scanner's three cameras would see on a way round it. The program plays that as if it came
from a scanner, and builds, refines, meshes and compares it as it would any other. The comparison is with the bracket as it
was drawn; the scanned one differs a little on purpose: one hole sits 0.8 mm off, the round post is 0.7 mm lower, and the rib is
0.6 mm thicker. In the picture of the assistant a small script, [agent.js](agent.js), stands in for the AI. Its
commands and the numbers that it tells are real. For that picture the program gets an empty home and search path, so that it
cannot find, show or start a real agent of yours.

To take them again, for a new version or a new look (Windows, a graphics card, [Node](https://nodejs.org); no scanner):

```powershell
cargo build --release
$env:EINSTAR_DEMO = "C:\some\empty folder"
cargo test --release -p einstar-probe -- --ignored a_recording_of_a_made_up_bracket
tools\pictures.ps1 -Demo $env:EINSTAR_DEMO
```

The same file makes a second, small recording of the bracket (15 MB), which a release has in its zip for trying the program
without a scanner. `tools/release.ps1` does that by itself.

The test makes the recording once (about 350 MB); it stays good until the scanner's cameras or the bracket are
changed in `crates/einstar-probe/src/demo.rs`. The script opens the program for some minutes behind your other windows and writes
`scanning.png`, `processing.png`, `dfm.png`, `inspection.png` and `assistant.png` here. Look at each before you publish it.
