# Changes

## 0.3.3 (1 January 2027)

- The list of saved scans shows scans from EXStar by their name, with the project group below it.
- The window is ready for "Make mesh" and the scan coach; both show once the program has them.

## 0.3.2 (1 January 2027)

- Starts with a double click: a shortcut in the program's folder, its own icon and no console window. Starting
  it a second time shows the window that is already open.
- Stop now also holds while a board calibration is about to begin, and the lights cannot go on while a
  calibration is being worked out.
- `einstar-probe --version`, a README and this changelog.

## 0.3.1 (1 January 2027)

- `program.log` beside the scans says when the program started and ended, and why it ended.
- Stickers and tags seen live no longer show through an object in front of them.
- The page shows the version, too.

## 0.3.0 (1 January 2027)

- Tracking is no longer pulled aside by the person holding the scanner: the thing in the middle of the picture
  counts first. On our test scans 89 % of the frames are placed right (83 % before), and 0.8 % wrong (5 %).
- The program shows its version in the window.

## 0.2.0 (1 January 2027)

- New surface shows at once, however big the model is: only the parts that changed are built and drawn.
- A scan that gets too big goes on with coarser detail instead of stopping.
- Saves models as `.asc`, too: the points alone, as plain text.
- EXStar projects: open their frames as a scan, show the model EXStar made, or save a scan as a new project.
- The window shows stickers and tags in the 3D view before a scan begins, and how many there are.

## 0.1.0 (1 January 2027)

The first numbered version.

- Runs the Einstar: live pictures, depth and tracking, and a model that grows on the graphics card.
- Saves every scan while it is made; saved scans can be opened, continued and refined.
- Cuts, fills holes, hides the table, measures, and saves PLY, STL and OBJ.
- Its own window, built on SolidCraft's interface parts, beside the page in the browser.
- Round stickers in several sizes, and printed tags with numbers, with a list to choose what is looked for.
- Calibration: a check with ordinary pictures, and a guide round the board.
- Control by AI agents and scripts: one list of commands, MCP, shell, and a skill that explains scanning.
