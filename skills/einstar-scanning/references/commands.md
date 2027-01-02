# Commands

`find_commands {"query": "words"}` gives the exact parameters. Marks: **reads** only looks, **changes** can
be set again, **files** writes files, **lights** and **overwrites** need `confirm: true`. A batch takes
those marked with *b*; when one step is refused, none of it is done.

| Command | Mark | Does |
|---|---|---|
| `state.read` *b* | reads | What is going on now (tool `state`) |
| `state.wait` | reads | Waits for ready, frames, lights_on or lights_off (tool `wait`) |
| `scanner.start` *b* | lights | Lights and cameras on, without scanning |
| `scanner.stop` *b* | changes | Lights off. Never needs a confirmation |
| `scanner.brightness` *b* | changes | -3 to 3 steps, for dark or bright objects |
| `scanner.color_light` *b* | lights | White light and colours on or off; off needs no confirmation |
| `outside.read` | reads | Whether a phone or tracker fixed to the scanner says where it is, and how well that goes |
| `outside.use` *b* | changes | Listens to one, or no longer. `network` also takes places from anybody on the same network, without a password: it needs `confirm`, so ask the person first |
| `outside.feed` | changes | Gives such places, for programs that do not send them by UDP |
| `outside.forget` | changes | The device was taken off or sits another way now |
| `scan.sounds` *b* | changes | Tones while scanning: lost, found again, too near, too far |
| `scan.start` *b* | lights | Scans, or goes on after a pause; adds to the scan that is open. With `frames` it pauses by itself at that many |
| `scan.pause` *b* | changes | Pauses; the lights stay on |
| `scan.new` *b* | changes | Empty scan; the old one stays saved |
| `scan.detail` *b* | changes | Distance between points for the next scan or refining, 0.2 to 3 mm |
| `scan.range` *b* | changes | Uses only what lies between two distances from the scanner |
| `markers.list` *b* | reads | Kinds of stickers and tags, and which are looked for |
| `markers.tick` *b* | changes | Looks for one kind, or no longer |
| `scan.list` | reads | Saved scans, those in projects as `project/scan` |
| `scan.open` *b* | changes | Opens a saved scan; lights go off; then wait for ready |
| `scan.copy` | files | Copies a saved scan under a new name |
| `scan.rename` | changes | Gives a scan a title for people; its name here stays |
| `scan.show` | changes | Shows another scan of the project beside the open one, or hides it |
| `scan.place` | changes | Finds where a scan lies in its project; `way` looks only by `tags`, `stickers` or `surfaces`; `to`, and `place` or `points`, when it is not sure; then wait for ready |
| `scan.unplace` | changes | Forgets that place |
| `scan.settle` | changes | Lays all scans of the open project that are in place on each other at once; then wait for ready |
| `scan.join_all` | files | Makes one new scan of all in the open project that are in place, and opens it; then wait for ready |
| `scan.import` | files | Copies a scan into the open project or another one; the original stays as it is |
| `scan.delete` | overwrites | Puts a scan into the Recycle Bin; `bytes` as `scan.list` gives them |
| `project.list` | reads | Projects with their scans, the open one, and scans in none |
| `project.new` | files | Makes an empty project and opens it |
| `project.open` | changes | Opens a project with the scan that was open in it last; then wait for ready |
| `project.close` | changes | Leaves the open project; new scans are on their own then |
| `project.undo` | changes | Lays the scans where they were before the last `scan.place`, `scan.settle` or `scan.unplace`; `undo` in `project.list` names that step |
| `project.rename` | changes | Gives a project another title |
| `project.delete` | overwrites | Puts a project with all its scans into the Recycle Bin; `scans` and `bytes` as `project.list` gives them |
| `project.save_file` | files | Saves a project, or a scan in none, as one file (`.escan`); without `project` or `scan` the open one. `overwrite` needs `confirm: true` |
| `project.open_file` | files | Unpacks such a file beside the other scans and opens it, or opens what is here of it already (`new` is false then; `again` makes a second one); then wait for ready |
| `project.file_info` | reads | What is in such a file, without opening it |
| `exstar.open` *b* | files | Makes a new scan from an EXStar project and opens it, or a project of one with several scans; then wait for ready |
| `exstar.show` *b* | changes | Shows the finished model EXStar made of a project, to look at, measure and export |
| `exstar.save` *b* | files | Saves the scan, or with `whole_project` all scans in place, as a new EXStar project in a new folder; then wait for ready |
| `scan.match` | reads | How two saved scans lie to each other, by numbered tags both saw |
| `scan.advice` | reads | Gaps nobody looked into yet, the largest first, and what to do about them; `large` is one over much of the object; while paused |
| `scan.check` *b* | changes | Shows that to the person on the model, or puts it away. Only when they ask |
| `scan.fit` | reads | How two scans of one object lie on each other, also when it was turned over; takes some seconds |
| `scan.join` *b* | files | Makes one new scan of two and opens it, without the table; then wait for ready |
| `scan.back` *b* | overwrites | Takes the last frames out for good |
| `scan.refine` *b* | overwrites | Better places for all frames, then wait for ready |
| `scan.cancel` *b* | changes | Stops opening, joining two scans, refining, taking back, making a mesh, repairing, erasing, smoothing or dividing on it, comparing, saving or opening a project file, or saving for EXStar |
| `window.workspace` *b* | changes | Shows Scanning (scanner and points), Processing (from the points to the saved mesh) or Inspection (looking and measuring). Only Scanning while scanning is on |
| `scan.position` | reads | The box around the scan, its middle, and how it was moved from where the program put it |
| `scan.centre` | changes | Brings its middle over the zero point and stands it at height 0; `height`: stand, middle or keep |
| `scan.move` *b* | changes | Moves it by `x`, `y`, `z` mm |
| `scan.turn` | changes | Turns it `about` x, y or z by `degrees`, around its middle or the zero point |
| `scan.square` | changes | Turns it about z until its sides lie along x and y, the longer ones along x |
| `scan.axes` | changes | Lays the axes by something `at` a place: the flat `face` there becomes bottom, top, front, back, left or right; or the cylinder there, or the edge from `at` to `to`, lies `along` x, y or z. Bottom first, then front or an axis |
| `scan.align` | changes | Lines the scan up by one to three fitted shapes, the `datums` A, B, C: each a `shape` with the `face` it becomes or the axis it goes `along`, or neither for the nearest. Tells what they leave `open` and how far each leans |
| `scan.zero` *b* | changes | Puts the zero point on a place `at` the scan |
| `scan.position_undo` *b*, `scan.position_redo` *b* | changes | Takes back or does again one of these steps; kept with the scan |
| `scan.position_reset` *b* | changes | Back to how the program levelled it |
| `model.result` *b* | changes | Shows points, a quick surface, or the mesh |
| `model.mesh` *b* | changes | Makes the finished mesh, of the `type` open, clean or watertight, with its own detail, smoothing and number of triangles; then wait for ready |
| `model.table` *b* | changes | Hides the table, or shows it again |
| `model.holes` *b* | changes | The same for the quick surface: fills no holes, small ones or all |
| `model.cut` *b* | changes | Cuts away what is inside an outline, or with `keep` what is outside, through the whole depth or with `only_seen` only what is in front; or with `strokes` only what is within `radius_mm` of a line, as a brush does; or with `box` all that is outside of it |
| `model.uncut` *b* | changes | Takes back the last cut; `all` needs `confirm: true`, and there is no redo |
| `model.box` | reads | How many points lie outside of a `box` (`low_mm`, `high_mm`, `turn_deg`); without one, a box to begin with, round all that hangs together with what was seen best |
| `model.stray` | changes | Finds and marks the pieces of the points under `mm` (5) across that lie apart, lone points too, to look at before `model.delete_stray`; `hide` takes the marks off. With `what: "noise"` instead the points that stick out of the surface by more than `mm` (half the detail) and were seen little |
| `model.delete_stray` *b* | changes | Deletes those. It counts as a cut: `model.uncut` takes it back |
| `mesh.select` | changes | Chooses triangles of the made mesh: near points, in a box, inside an outline, a whole loose piece, a flat or a smooth area, what has the colour of a place, sharp bends, or all; replaces, adds or removes |
| `mesh.change_selection` | changes | More, less, whole pieces, the others, or nothing |
| `mesh.delete` | changes | Takes the chosen triangles out of the mesh. The scan stays as it is |
| `mesh.problems` | reads | Lists holes, bad spots and loose bits of the made mesh, each with its place and an `id`, and marks them in the window |
| `mesh.repair` | changes | Repairs those `ids`, or `what`: all, hole, bad or loose, as one edit; holes over `most_mm` (100) around are left |
| `mesh.stray` | changes | Chooses the loose pieces under so many `triangles` or `mm`, never the largest, to look at before `mesh.delete` |
| `mesh.erase` | changes | Takes the chosen bump or scar away and closes the place the way the surface around it goes |
| `mesh.fill` | changes | Closes one hole, by `id` or `at` a place on its rim; `follow`: flat, slope or curve |
| `mesh.bridge` | changes | Lays a strip across a long hole, `from` one place on its rim `to` another |
| `mesh.cut_flat` | changes | Cuts along a plane through `at`, keeps the side `keep` points to, and closes the cut flat |
| `mesh.mirror` | changes | Puts the side `keep` points to on the other side of the plane as well, mirrored and joined |
| `mesh.make_printable` | changes | Makes one closed body of the mesh for 3D printing, on a flat foot when the scan is open below; tells what was filled in, moved or lost |
| `mesh.check_print` | reads | Tells whether the mesh can be printed: closed, one piece, nothing through itself, walls at least `wall_mm` (0.8), a flat foot; `for` filament, resin or powder adds `gap_mm`, overhangs, and `opening_mm` for a hollow; with size, volume and thin places |
| `mesh.show_walls` | changes | Colours the mesh by how thick its walls are, for a `screenshot`: dark red to orange under `wall_mm`, yellow, then grey; `on: false` ends it. The mesh stays as it is |
| `mesh.smooth` | changes | Evens out ripples up to `mm` wide (3) on the chosen part, or on all of the mesh when nothing is chosen; `keep_edges: false` rounds sharp edges too |
| `mesh.fewer` | changes | Fewer triangles there: `keep_percent` (50), `triangles` in that part, or as few as stay `within_mm` of the surface |
| `mesh.more` | changes | Divides the triangles there until no side is longer than `mm`, or each into about four; the surface stays where it is |
| `mesh.flatten` | changes | Puts the chosen part into the plane that fits it best. Needs something chosen |
| `mesh.spikes` | changes | Takes back points that stick out like needles, there or on all of the mesh; `spikes` says how many |
| `mesh.even` | changes | Triangles of about one size, with sides of about `mm`; the shape and its sharp edges stay |
| `mesh.brush` | changes | `does` smooth, flatten or push along `points` (or `lines`, or `pixels` of a `picture`) with `radius_mm`, `strength`; push needs `mm`, below 0 for in |
| `mesh.push` | changes | Moves the surface by `mm`, out or in (below 0): room for a fit, or a place that stands out. `crossing` as in `mesh.thicken` |
| `mesh.sharpen` | changes | Makes a rounded edge sharp: choose the rounding along it first, for example with `mesh.select` by `bent` and `mesh.change_selection` grow |
| `mesh.thicken` | changes | Makes an open surface a solid wall of `mm`, behind it or `outwards`; whole pieces only. Thinner where a bend has no room for it: `thinnest_mm`. `crossing` above 0: it still runs through itself there |
| `mesh.hollow` | changes | Leaves a wall of `mm` of a closed mesh. There is no opening in it: a print in resin or powder needs one |
| `mesh.turn_over` | changes | Lets the surface face the other way |
| `mesh.repair_all` | changes | Finds and mends in one edit: bad spots, holes up to `holes_mm` (10) around, loose bits under `loose_mm` (5); says what is left |
| `mesh.remove_loose` | changes | Takes away all pieces smaller across than `mm` (5) beside the largest; `pieces` went, `left` are larger |
| `mesh.pieces` | reads | The loose pieces, largest first: `size_mm`, `area_mm2`, and `at` for `mesh.select` by `piece` |
| `mesh.save_chosen` | files | What is chosen as a file of its own: `format` 3mf, stl, ply, obj or glb, `path` |
| `mesh.keep` | changes | Keeps only what is chosen |
| `mesh.scale` | changes | The whole mesh larger or smaller: `percent`, `xyz_percent`, or `to_mm` for its length `along` x, y, z or the longest. The points keep their size |
| `mesh.undo`, `mesh.redo` | changes | Takes back or does again one edit of the mesh, `steps` of them or `all`; kept with the scan |
| `model.check` | reads | Size, surface, volume if closed, how well seen, open edges |
| `model.report` | reads | The report card the person sees: a few `lines`, each with a `mark` (good, fact, look, bad, unknown), what to `say`, the command that can `mend` it (null when only the person can, by scanning more), and `at` when it is about one place |
| `model.measure` | reads | Distance between two points |
| `model.section` | reads | Size, length and area of the outline where a flat plane cuts the model |
| `model.save_section` | files | Saves that outline as a DXF drawing for CAD. Needs a confirmation only to replace a file |
| `shape.fit` | changes | Lays a `kind` (plane, cylinder, sphere, cone) through the scan at `points`, or `pixels` of a `picture`: diameter, place, direction, how well it fits. One place is enough; kept with the scan |
| `shape.list` | reads | The fitted shapes, measured again if the scan has changed |
| `shape.find` | changes | Finds the largest flat faces, holes and round posts by itself, `most` at most; what is not sure is left out |
| `shape.to_design` | changes | While the scan is compared with a STEP file or a SolidCraft design: which face of it each shape is, the size that should have, and how far it is off |
| `shape.datums` | changes | Says which fitted shapes are the `datums` A, B, C, and moves nothing. Kept with the scan; `scan.align` and `compare.datums` take them when none are given |
| `shape.rename` | changes | Another name for the shape `id` |
| `shape.delete` | changes | Forgets the shapes `ids` |
| `dimension.add` | changes | A `distance` or `angle` between two shapes, or `diameter`, `flatness`, `roundness`, `cylindricity` of one, with `nominal`, `plus` and `minus` if there are any |
| `dimension.list` | reads | All of them with value, give or take, and right, wrong or too close to tell |
| `dimension.change` | changes | Another name or tolerance |
| `dimension.delete` | changes | Forgets the dimensions `ids` |
| `dimension.export` | files | Saves dimensions and shapes as a table, as CSV or with `format` pdf as pages to print. Needs a confirmation only to replace a file |
| `model.stickers` | reads | Stickers and tags the scan knows, and where |
| `model.picture` | reads | The model from any side (tool `screenshot`) |
| `model.export` | files | Saves PLY, STL, OBJ, ASC, GLB or 3MF; the mesh if there is a current one. STL and 3MF need one, or the model shown as a surface. `photos` puts the colour photos on GLB and OBJ. Needs a confirmation only to replace a file |
| `model.to_solidcraft` | files | Saves the mesh (STL) or else the points (PLY) into `exports` and opens it in SolidCraft, the CAD program, as a new design on the person's screen; refused if it is not installed |
| `model.pack` | files | Makes a folder in `exports` that an agent without these tools understands by itself, `for` any agent or `cad` to rebuild the part: README, mesh, shapes and sections as numbers, DXF, views, `photos` (cropped, whole or none). The scan stays as it is; `scan.cancel` stops it |
| `compare.open` *b* | changes | Lays a model of how the thing should be (STL, OBJ, PLY, 3MF; STEP and SolidCraft designs if SolidCraft is installed) on the scan and measures how far off the scan is; then wait for ready |
| `compare.place` *b* | changes | Says how it lies when that is not sure: a `way`, or three `points` or more that are on both; then wait for ready |
| `compare.datums` | changes | Lays the design on up to three fitted `shapes`, the datums A, B, C of its drawing, instead of fitting all of it; then wait for ready |
| `compare.look` *b* | changes | What the window shows of it: distances, a way, the scan or the reference alone, or nothing |
| `compare.result` | reads | The numbers, once it is sure; `within_mm` is the tolerance |
| `compare.report` | files | Saves them as a PDF: a page with the numbers and two views, the places that are too far off, and the dimensions and shapes measured on the scan. Needs a confirmation only to replace a file |
| `compare.close` *b* | changes | Forgets the reference |
| `calibration.sheet` | files | Saves the printed calibration board as a PDF. Needs a confirmation only to replace a file |
| `tags.sheet` | files | Saves an A4 sheet of numbered tags to print. Needs a confirmation only to replace a file |
| `window.view` *b* | changes | Turns what the person sees to a side or a spot, to show them something. Same words as `model.picture` |
| `camera.picture` | reads | What a camera sees (tool `screenshot`) |
| `calibration.read` | reads | How a check or calibration goes, its result, which one is in use; `wait_s` waits for the end |
| `calibration.check` | lights | Says from pictures of any scene how good the calibration is |
| `calibration.guide` | lights | Leads the person round the calibration board or the printed sheet |
| `calibration.finish` | changes | Makes do with the pictures there are, 9 at least |
| `calibration.stop` | changes | Ends a check or a calibration, lights off |
| `calibration.use` | changes | The scanner's own calibration, the new one or an earlier one. All but `factory` need `confirm: true` |

Good to know:
- While a project is open, `scan.new`, `exstar.open` and scanning put new scans into it. `scan.open` of a scan
  in another project, or in none, changes to that. What copies or deletes scans is refused while anything works.
- `place` in `project.list` tells how a scan was put in place, against which one and how far apart they lie; null when it was not.
- A scan with `copy_of` in `project.list` is a copy; the scan named there stays when it is deleted.
- `scan.open`, `scan.refine` and `scan.back` only begin the work. Until it is done, more work of
  this kind and exports are refused, and while opening also settings. `scan.new` and `scan.cancel` stop it. Failures of the work itself show as `message` in the state.
- `exstar.save` needs a scanner that was connected at the start, for its cameras. Its result is the `message`
  in the state. It never replaces anything and never writes into a folder that holds an EXStar scan.
- A model from `exstar.show` has no frames: cutting, holes, table and refining need `exstar.open`.
- `scan.join` makes nothing when it is not sure how the two fit. Then `scan.fit` says why. If it gives several
  ways, show them to the person and pass the `place` of the right one. Do not take the first just because it is
  first: they fit about equally well. If there is none, pass three `points` or more that are on both.
- `compare` under `scan` in the state tells whether it is `sure` how the reference lies. While it is not, there are
  no numbers and `why` says what is wrong. If there are several `ways`, show them to the person (`compare.look` with
  `at: "way"`, or `screenshot` with `show: "distance"`) and pass the right one. Do not take the first just because
  it is first. Never try units until one fits: ask in which unit the file was saved.
- `adding` under `scan` in the state is there while the window asks how two scans fit. With `putting: true` it is about a
  place in the project, which your own `scan.place` may have begun; otherwise the person is adding a scan. What would
  change the open scan is refused. Let them finish. `scan.cancel` ends it, if they ask for that.
- Opening a scan brings its own detail, range, cuts and holes. Change settings after it is ready.
- `mesh.*` works on the mesh that `model.mesh` made, and shows it. Edits never change the scan. Making the mesh anew
  loses them: `model.mesh` then needs `lose_edits: true`, which also needs `confirm: true`. Ask the person first.
- A picture's number goes with `model.cut`, `model.measure` and `mesh.select`. The last 12 are known.
- `scan.new` and `scan.open` refuse to leave a scan that could not be saved, for example with a full disk.
  `discard_unsaved: true` leaves it all the same and needs `confirm: true`.
- A refusal has a `kind`: `bad` (parameters), `missing` (no such command, scan or picture), `conflict` (not
  now), `unconfirmed` (needs confirm), `unreachable` (no live view).
