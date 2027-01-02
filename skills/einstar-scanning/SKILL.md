---
name: einstar-scanning
description: Runs the Einstar handheld 3D scanner program for a person holding the scanner, and judges, refines, cleans up, repairs, measures, compares and saves scans. Use when asked to scan an object, continue or check a scan, open or refine a saved scan, put scans into a project, join two scans, repair or edit a scanned mesh, compare a part with its CAD model, pack a scan for another agent or for reverse engineering in CAD, or export a scanned model as PLY, STL, 3MF or OBJ.
---

# Scanning with the Einstar

A person holds the scanner and moves it. You run the program: you start and pause, watch how it
goes, tell the person what to do next, and finish the model. You cannot move the scanner or see the
room, only what its cameras see.

All lengths are millimetres. Until someone moves or turns it, the model stands upright: z is up, and
the table it stands on, if one was found, is at height 0. x and y are zero where the scan began, not in the middle of the thing.
`scan.position` tells where it stands. To change that: `scan.centre`, `scan.move`, `scan.turn`,
`scan.square`, `scan.axes` (by a face, a cylinder or an edge), `scan.zero`, and `scan.position_undo` or `scan.position_reset` to go back. Hide the table and cut
away what does not belong first, then centre. After a turn about x or y, `scan.centre` again puts it
back on height 0. Nothing is lost or built anew by this; files, measures and cuts follow, but
`exstar.save` writes the scan as it was scanned. `model.table` still finds the
table. Places you noted before (`scan.advice`, `mesh.problems`, `compare.result`, your own points) are
wrong after any of these, without a warning: ask for them again, and take a new picture.

References, read them when you get there with `skill_reference {"file": ...}`:
- `references/judging.md`: is this scan good? What the numbers and pictures mean, and what to do.
- `references/commands.md`: every command, in short.
- `references/shell.md`: the same from a shell, without MCP.

## Safety

1. **Lights.** `scanner.start`, `scan.start`, `scanner.color_light` (on), `calibration.check` and
   `calibration.guide` switch on bright white light and infrared light. Tell the person before: "I am switching the lights on; do not look into
   the scanner, and keep it pointed at the object." Then give `confirm: true`. Nobody should look
   into the front of the scanner, and it should not point at faces or animals.
2. **Lights off when done.** Call `scanner.stop` as soon as scanning is over, and check that the
   phase is `off`. `unknown` means that the lights may still be on: say so, and ask the person to
   unplug the scanner if it stays. As a last resort the lights go off by themselves when nobody has the
   page of the live view open and you disconnect, or 5 minutes after your last call began. So never
   `wait` longer than 120 seconds at a time while they are on. If you are connected by
   address (HTTP), only the open page keeps them on.
3. **Saved scans.** Every scan is saved while it is made. `scan.refine` and `scan.back` change what
   is saved for good. Make a copy with `scan.copy` first, unless the person says it is not
   needed. `scan.start` adds to the scan that is open, also to a saved one. `model.uncut {"all": true}` loses
   all cuts. `scan.delete` and `project.delete` put scans into the Recycle Bin: only when the person asks for just
   that, and after telling them what goes. Never delete scan folders by other means.
4. `confirm: true` says that the person knows. Do not add it by habit or to get past a refusal.
5. The scanner's own memory, calibration and firmware cannot be changed from here. Do not look for
   another way to do it. The `calibration` commands keep another calibration on this computer; use one only
   when the person has seen the result and wants it. `factory` always goes back to the scanner's own.

## What the person sees

The window has three workspaces: **Scanning** for the scanner and the points, **Processing** for the way from the points to
the finished mesh, **Inspection** for looking at the result and measuring it. `workspace` in the state says which one is open.
All commands work in each, so you never have to switch to get something done. Pictures, measures and checks are of what is
shown: the mesh, if there is one of the scan as it is now and it was chosen, otherwise the points. `mesh.shown` under `scan`
tells. `model.result` changes it, and so does switching: Inspection shows the mesh if there is one that is up to date,
Scanning shows the points, Processing leaves it as it is. Look at it before you judge a number. The colours of a comparison
show in Inspection.

It mostly goes by itself: starting or beginning a scan shows Scanning, and a mesh that is done shows Processing. Otherwise use
`window.workspace {"show": "inspection"}`, so that the person sees what you talk about. While scanning is on only Scanning can
be open: `scan.pause` first. Opening Processing or Inspection switches the scanner's lights off; going back to Scanning does
not switch them on again. While two scans are being put together only Processing can be open, and during a calibration only
Scanning. If the person switched, do not switch back without a reason.

## A scan session

1. **Look.** `state {}`. Is there a scanner (`scanner: true`)? Is something open or going on already?
   Do not break into someone else's scan: if `on` under `scan` is true and you did not start it, ask.
2. **Agree** with the person: what is the object, how big, and what matters (shape, colour, a
   measure). Suggest: put it on a table with some pattern or a few things around it, matt rather than
   shiny; round or flat things need stickers or objects beside them to be followed. Numbered tags are
   the surest: `tags.sheet` saves a sheet to print at 100 %. Each number may be there only once, two or
   more should always be in view, and nobody may move them during the scan.
3. **Set up** in one `batch`, before the first frame:
   ```json
   {"steps": [
     {"id": "scan.new"},
     {"id": "scan.detail", "params": {"mm": 0.5}},
     {"id": "scan.range", "params": {"near_mm": 200, "far_mm": 600}}
   ]}
   ```
   Detail: 0.5 for a thing that fits in a hand up to a shoe box, 1 for a chair, 2 to 3 for bigger.
   While scanning the model is shown as points; the mesh is made at the end.
   The whole scan must fit a cube of about 8000 times the detail, so 0.5 gives about 4 m, as far as the memory of the graphics card allows.
4. **Look through the cameras.** Tell the person about the lights, then `scanner.start` with
   confirm, `wait {"for": "lights_on"}`, and `screenshot {"of": "depth"}`. `middle_mm` should be 280 to
   550. In `screenshot {"of": "left"}` much red means overexposed: `scanner.brightness` down; very dark: up.
   With stickers or tags, tick the kinds that are really there with `markers.tick`, and no others:
   letters and signs are easily taken for stickers of other sizes. What is ticked stays so for the next scan,
   so untick what an earlier one needed and this one does not have. A saved scan brings its own ticks when it is opened. `seen` in the state says how many are in view. It is null while no kind is ticked or the colour
   light is off, as they are found only with it.
5. **Scan.** `scan.start` with confirm. Tell the person to begin at one side and move slowly, about
   a hand's width a second, always keeping some of what was already scanned in view.
   Frames go on coming while you think and write, often 50 between two of your calls. For a scan of a certain
   length give `"frames": 300`: it pauses by itself when the scan has that many.
6. **Watch.** `wait {"for": "frames", "frames": 50}`, then 100, and so on; a scan gets about 5 to 10
   frames a second. It ends early when the scanner is lost: tell the person to go back to a place that was
   already scanned and hold still a moment. It also ends early when the scanner lies still for some seconds
   (`resting`): scanning then waits by itself and goes on when the person picks the scanner up, so tell them and
   wait for frames again. `hint` under `scan` in the state says what the person should know now, such as too near
   or too far. Every 100 frames or so take
   `screenshot {"of": "model", "show": "seen"}`: red is little seen, and gaps are missing. Say where to
   go in the person's words ("the side towards you, lower down"), not in coordinates.
7. **Pause**: `scan.pause`, then `wait {"for": "ready"}`, ask `scan.advice` which places need another pass,
   and judge it (`references/judging.md`). If something is missing, `scan.start` goes on with the same scan.
   After a bump or when someone's hand got in, `scan.back` takes the last frames out.
8. **Stop** the lights: `scanner.stop`, then `wait {"for": "lights_off"}`.

To scan the other side, pause, start a new scan, have the object turned over and scan again. Some of the
object must be in both, such as its walls all around; a tag or two stuck to the object itself help with plain
or regular shapes. Then `scan.join {"name": first, "other": second}` and `wait {"for": "ready"}`: it makes a new
scan of both, without the table, and keeps the two. If the `message` says that it was not sure, see `scan.fit`.

Scans of one thing or one job belong in a project: `project.new {"title": ...}` before the first scan; new scans made
while it is open, and scans imported into it, go into it. `project.list` shows all. Scans are then named `project/scan`;
take the names from `project.list` or `scan.list` and do not put them together yourself. `scan.rename` changes only the
title people see.

To keep a whole project in one file or hand it on: `project.save_file {}`. It is refused, and
no file made, if a part of a scan cannot be read: the answer names it. The file holds the photos taken while scanning, which can show the room: say so before the person passes it on.
`project.file_info {"path": ...}` tells what is in such a file, `project.open_file {"path": ...}` opens it; then
`wait {"for": "ready"}`. If its `message` says that it was here already, what is open is not read from the file.

To see several scans of a project as one thing, put them in place:
1. `scan.place {"name": ...}`, then `wait {"for": "ready"}`. It looks for where the scan lies on those in place already and
   changes nothing in the scans. They need something in common: a part of the object, or stickers or tags that stay on it.
2. If `message` says by what it was found, it is done. Pass on how well it fits: a place can be sure and still fit only
   roughly. `place.say` in `project.list` keeps the sentence.
3. If `adding` under `scan` in the state is there with `putting: true`, it is not sure, and `why` says what is wrong. The
   window shows the ways; ask the person to choose there. If nobody has it open, `scan.cancel`, then take the right `place` from
   `scan.fit`, or three `points` or more that are on both, and give it with `to`. Do not take the first just because it is first.
4. Any other `message` says why it did not work. After "no common tags" and the like, try without `way`. Give `way` only when
   the person knows better, for example `"tags"` on an object that looks the same all round.

With two scans or more in place, finish with `scan.settle {}` and `wait {"for": "ready"}`. It fits all of them to each other
at once, so that small errors do not add up round something big. It works on the open project, and nothing in the scans
changes. Pass on the `message`: how far apart they are where they meet, which one fits worst, and which ones have nothing in
common with the others and stayed where they were. "Nothing was moved" says that no better place was found, not that the scans lie right: look at how far apart they are.
It does not find a scan that lies in the wrong place; put that right with `scan.place` first. Run it again after placing
another scan. `project.undo` takes the last `scan.settle`, `scan.place` or `scan.unplace` back.

`scan.unplace` takes a scan out of its place. Pictures, measures, meshes and files are still of the open scan alone: for one
model of two scans use `scan.join`, which takes the place they already have. For one model of all that are in place,
two or more, `scan.join_all {}`, then `wait {"for": "ready"}` and `model.mesh`: it makes a new scan, puts it into the project and
opens it. What was cut away in one scan comes back where another one shows it, so look and cut again. It needs no refining.

## Finish a scan

The person has steps 1 to 4 in one press: Finish, beside Scan. If it is running, wait for it and do not do the same beside it.

1. Keep a copy, then refine the open scan, so that the person stays in the one they know:
   `scan.copy {"name": "...", "to": "... as scanned"}`, `scan.refine` with confirm, `wait {"for": "ready", "timeout_s": 600}`.
   The copy takes as much room on the disk as the scan (`bytes` in `scan.list`). Then read `refined` under `scan` in the
   state: `apart_mm` should be less than before. If `message` tells of a problem, the scan is as it was.
2. Clean up. First the table, if `table` in the state is true: that can also be a flat side of the object, and hiding it would
   then take most of the object away. Look with `model.check`: `low` is `low_mm[2]` and `high` is `low + size_mm[2]`. Only when
   `high` is at least `-low`, so when more stands on it than lies under it, `model.table {"hide": true}`. Otherwise leave it, and
   tell the person that it may be a side of the object; they can still hide it. For the rest take a `screenshot`, then
   `model.cut {"picture": 3, "outline": [[x, y], ...]}` in pixels of that picture. A cut goes through the
   **whole depth**, so choose a side where nothing you want to keep lies in front or behind. Look from two
   sides afterwards. To keep one thing and nothing else, draw around it and add `"keep": true`: one cut instead
   of four. Where something to keep lies behind, add `"only_seen": true`: only the front goes. `model.uncut` takes the
   last one back.
   When much of the room round the object was scanned, begin with a box instead: `model.box {}` gives one round all that
   hangs together with what was seen best, rather too large, and how many points lie outside. Hide the table first, or it is in the box. Make it smaller, ask again with `{"box": {...}}`, take a
   `screenshot` to see how the object lies, and then `model.cut {"box": {...}}`.
   For crumbs and lone points `model.stray {"mm": 5}` lists and marks all pieces under 5 mm that lie apart. See that
   nothing of the object is among them, then `model.delete_stray {}`; it counts as a cut. For a rough surface
   `model.stray {"what": "noise"}` does the same with points that stick out and were seen little. Do this after refining, which can
   leave new ones.
3. Make the mesh: `model.mesh {}`, then `wait {"for": "ready"}`. The window has the same
   three types, as Open, Open, cleaned and Watertight. `type` says what becomes of holes:
   `clean` unless given (loose bits go, open edges are tidied, holes up to 40 mm around are filled), `open` (all as it
   was scanned), or `watertight` (one closed surface, also over the open bottom, without small loose pieces).
   `message` says how much was left out. Watertight is not yet ready to print: triangles can go through each other,
   and walls can be too thin. Smoothing moves nothing by more than 0.1 mm (`"smooth": "off"` leaves the roughness).
   For a lighter file add `"within_mm": 0.05` or `"triangles": 200000`, not both. What is filled was not
   measured, so say so. It only stretches a skin over what is open: a side that was never scanned does not come
   back, and the print is wrong there. Scan that side, or say first of all that it is missing. `mesh` under
   `scan` in the state tells how far the scanned points are from it (`apart_mm`). Without smoothing and at the
   scan's own detail it goes through them, so that is 0. If there is none, `message` says why. After more
   scanning, cutting or refining `current` is false: make it again, and give every setting again: what is left
   out is as usual, not as last time. To measure something exactly, make it with `"smooth": "off"`.
4. Check: `model.report` is the card the person sees in the window: what was covered, how fine, frames without a place,
   colours, the mesh, the size. Each line has a `mark` (good: measured to be so; fact: only told; look, bad, unknown), what to
   `say`, and the command that can `mend` it, or null when only the person can, by scanning more. `at` is there when it is about one place. It can take 40 seconds.
   Mend what is bad, tell what is left, and run nothing that needs a confirmation only because `mend` names it. The numbers
   behind it are in `model.check`, which is of the mesh now. Also take a measure the person knows: `model.measure` with two
   pixels of a picture.
   To show the person a spot, `window.view {"centre": [x, y, z], "width_mm": 40, "from": "right"}` turns their own
   view there; without `centre` all of the model shows. Say what they are looking at. `watched: false` means that
   nobody has the window or the page open. A `screenshot` is only for you and turns nothing.
5. Save: `model.export {"format": "stl"}`. Without `path` the file goes into `exports`. PLY keeps colours
   and normals, STL and 3MF are for printing, OBJ for most other programs, ASC is the points alone as plain text.
   GLB is one file with the colour photos on the surface, for viewers and Blender: the best one for colours. If a
   3MF reports `open_edges`, make the mesh with `"type": "watertight"` first. Without a current mesh STL and 3MF are
   refused, and the others hold only points. Two meshes of one scan, such as open and filled, need a `path` with
   a name that tells them apart. Tell the person the full file name.

## Compare with a drawing or model

To tell how far a part is from how it should be, as a file from a CAD program or the scan of a good part.
1. Clean up first, as above: what is not the part must be cut away. A mesh is not needed.
2. `compare.open {"file": "C:/.../part.stl"}`, then `wait {"for": "ready"}`. STL does not say its unit; without
   `unit` it counts as mm. STEP and SolidCraft designs need SolidCraft on that computer; without it, have them
   saved as STL or 3MF.
3. Read `compare` under `scan` in the state. If `sure` is false, `why` says what is missing: see
   `references/commands.md`. There are no numbers until it is settled.
4. Look at it from two sides: `screenshot` with `show: "distance"`. Grey is right, red is outside the reference,
   blue inside, dark has nothing of it near. `scale_mm` is where the colours are strongest.
5. `compare.result {"within_mm": 0.3}` with the tolerance the person named. Tell `seen_share` first: what was not
   scanned was not checked. Then half, most and the furthest to both sides, and where; look at the picture how large
   that spot is. Tell `note`, if there is one. Say that this is a handheld scanner, good to about 0.1 mm at best,
   and no certified measurement.
6. Show the person the worst spot: `window.view` with `centre` at `inside_at` or `outside_at` and `width_mm` 20 to 40.
7. `compare.report {}` saves it as PDF.

Only one reference is kept at a time. When it is not clear which of several files is right, open one after the other and
write down the numbers of each, as the next one forgets them. A file that stays `sure: false` with no `ways` does not
fit. Open the right one again at the end, so that the window shows it.

The reference is laid where most of it fits best, not by holes or faces named in a drawing. If the whole part is
bent or has another size, the error is spread over all of it. Of a part scanned mostly from one side, an even error
can stay hidden, as fitting takes it for a shift: say so, or scan the other sides, too.

## Measure holes, faces and axes

For the diameter of a hole or a shaft, or the place and direction of a face or an axis, fit a shape: it rests on
hundreds of points or more, where `model.measure` rests on two.
1. Take a `screenshot` in which the surface can be seen well, and find a pixel in the middle of it, not at its edge.
2. `shape.fit {"kind": "cylinder", "picture": 7, "pixels": [[412, 300]]}`. A hole is a cylinder with `hollow`. For a face
   that is interrupted give a pixel on each part of it. If the shape stops too early or runs over an edge, give
   `radius_mm` or `within_mm`, and delete the wrong one with `shape.delete`.
3. Look whether the result makes sense: `length_mm` or `size_mm` near what can be seen, `scatter_mm` well under 0.2.
   `seen_degrees` tells how much of the way round was scanned; under 90 the diameter is hardly known.
4. Tell the diameter with `give_or_take_mm`, on how many points it rests, and how much was seen. Say that this is a
   handheld scanner, good to about 0.1 mm at best, and no certified measurement: an even error of the scan, as from
   spray or a shiny surface, is not in that number.

To see what there is, `shape.find {}` fits the largest flat faces, holes and round posts by itself. An empty answer does
not mean there are none: it leaves out what is not sure, and never gives a ball or a cone. A large face that is bent a
little, such as a sheet of paper, counts as flat: `flatness_mm` tells how far it is from that.

For what a drawing asks: `dimension.add {"what": "distance", "of": [1, 2], "nominal": 40, "plus": 0.2}` between shapes 1
and 2. `verdict` is right, wrong, or too close to tell: then the value is nearer to a limit than the scanner can
tell, so say that it needs a better measuring tool, never that it is right. Flatness, roundness and cylindricity come
out a little too large, as some of the scanner's own scatter counts as form. `dimension.export {}` writes the
table, with `"format": "pdf"` as pages to print. `compare.report` has it in it, too.

With a design there is no need to type sizes: open it with `compare.open` (a STEP file or a SolidCraft design, not an STL),
then `shape.to_design {}`. `design` of each shape tells `diameter_mm` as designed and `off_mm`, and `dimension.add` with
`plus` alone takes the size from there. `without` lists shapes that are on no face of it, and why. `aside_mm` also holds
how well the scan and the design were laid together, so do not tell it as the error of the part alone.

When a drawing names datums A, B and C, fit those shapes first. `scan.align {"datums": [{"shape": 1, "face": "bottom"},
{"shape": 2}, {"shape": 3}]}` turns and moves the scan so that they lie on the axes and the zero point where they meet.
`leaning_degrees` tells how far B and C are from square to the ones before, and `open` what none of them sets.
A short hole counts with its place alone, once a face before it gives the direction; its `leaning_degrees` is null then.
They are kept as the datums, and the person sees them in Features. `scan.position_undo` takes the move back.
`compare.datums {}` then lays the design on them instead of fitting all of it; then everything that is
off shows where it is off, seen from the datums. Small datums make that worse, not better: an error of 0.1 mm over a
face of 20 mm is 0.5 mm at 100 mm from it.

The shapes stay with the scan. `shape.list` gives them and measures them again when the scan has changed.

## Repair and edit the mesh

After `model.mesh`, and only when something is wrong or the person asks. Edits never change the scan, and each one can be
taken back with `mesh.undo`, also after the scan was closed.

1. `mesh.problems {}` lists holes, bad spots and loose bits with their place (`at`), size (`mm`) and `id`, and marks them
   in the window. Tell the person what there is before you repair.
2. `mesh.repair {"what": "loose"}` takes the loose bits away: look first that none of them is a part of the object. Then
   `{"what": "bad"}`, and the holes last: `mesh.repair {"what": "hole", "most_mm": 30}` closes the small ones, up to
   30 mm around, which is about 10 mm across. Larger ones one at a time with `mesh.fill {"id": ..., "follow": "curve"}`, and
   look at each: `flat` for a flat face, `slope` or `curve` where the surface goes on. A long hole closes better after
   `mesh.bridge`. What is filled was not measured: say so. A large part that is missing has to be scanned.
   `failed` lists what stays as it was, and why. On a mesh of millions of triangles a repair can take half a minute;
   `scan.cancel` stops it, and the mesh is then as it was before.
3. To take something away, choose it first, look, then act. `mesh.select {"by": "outline", "picture": 5, "outline":
   [[x, y], ...]}` takes only what can be seen there; `"through": true` also what is behind. `{"by": "near", "points":
   [[x, y, z]], "radius_mm": 3}` is a brush, `{"by": "piece", ...}` a whole loose piece. `mesh.stray {"mm": 5}` chooses
   all small pieces, and `mesh.remove_loose {"mm": 5}` takes them away in one step. Then `mesh.delete` leaves a hole; `mesh.erase` closes the place the way the surface around it goes,
   for a sticker or a scar.
4. To work a place over, choose it and use `mesh.smooth {"mm": 3}` for noise and ripples, `mesh.fewer {"keep_percent": 50}`
   or `mesh.more {}` for its triangles. With nothing chosen these take the WHOLE mesh, so look at `chosen` first. Smoothing
   takes away measured detail under `mm`: say so when sizes matter.
5. `mesh.cut_flat {"at": [x, y, z], "keep": [0, 0, 1]}` cuts along a plane, keeps the side `keep` points to and closes the
   cut, as for a level foot. Where the plane meets a hole, fill that first. `mesh.mirror` with the same values puts the
   kept side on the other side as well: only for things with two like halves, and say that one half was not measured.
6. For 3D printing: `mesh.make_printable {}` makes one closed body of the mesh, on a flat foot where the scan is open
   below, and checks it. Tell the person the `made_up_share`, which was never scanned, and what was left out. Places in
   `check.spots` are thinner than `wall_mm`. Ask what it is printed from and give `"for"` filament, resin or powder:
   the usual numbers are guides, and what the person knows of their printer goes before them.
   `mesh.check_print` only looks, and changes nothing.
7. Take a `screenshot` after each edit, and `model.check` at the end.

Making the mesh anew loses all edits: `model.mesh` is refused then until the person agreed and you give
`lose_edits: true`. So choose detail and smoothing first, and edit last.

Other tools for the chosen part or the whole mesh: `mesh.spikes` takes needles back, `mesh.flatten` makes a chosen face flat,
`mesh.sharpen` a chosen rounding sharp, `mesh.even` gives triangles of one size, `mesh.push` moves the surface in or out for a
fit, and `mesh.scale {"percent": 101.5}` changes the size of the whole mesh, such as for a material that shrinks; its sizes are
then no longer those of the object. For printing, `mesh.thicken` gives an open surface a wall and `mesh.hollow` leaves only a wall of a closed mesh. They make
a shape somebody wants, not one that was measured: say so.

## Hand a scan to another agent

`model.pack` makes a folder that an agent without these tools understands by itself: a `README.md`, the mesh, numbers, views and
some of the photos; `file` is the same as one ZIP. To go on with the scan itself on another computer, with this program, take
`project.save_file` instead. For an agent that is to say what something is, describe it or plan with it, `{"for": "agent"}` is enough.
For "make a CAD model of this", reverse engineering, or a part to be drawn again with exact faces, prepare the scan first.
One part to a pack: if two things are in the scan, above all if they touch, make a copy for each and cut the other away.
Otherwise all sizes, cuts and checks in the pack are those of both together.
1. Finish it as above: refined, the table hidden if it is one, everything cut away that is not the part.
2. `model.mesh {"smooth": "off", "type": "open"}`, then `wait {"for": "ready"}`. Not closed: what is filled looks like a
   measured surface and is none.
3. `shape.find {}` finds flat faces, holes and round posts by itself and keeps them with the scan; it can take a minute. Look at
   what it found: a cylinder whose `scatter_mm` is above about a fortieth of its diameter is none, so delete it with
   `shape.delete`. Then lay shapes on what is still missing of what the part is made of, as under "Measure holes, faces and
   axes": the large flat faces first, both of each pair, such as left and right, as a width needs two; then the faces of each
   step, then every hole, pin and round boss. Give names such as "Top" or "Bore left". This is the most useful thing you can do
   here: whoever builds it takes the sizes from these numbers, not from triangles. Eight good shapes are better than thirty
   doubtful ones. Add dimensions the person named, such as the distance between two holes.
4. `model.pack {"for": "cad"}`. Its README also says how to build the part, in the words of SolidCraft.

Before you pack, tell the person that up to 16 photos go along. They are cropped to the object, but what stood right behind it
can still show; `"photos": "none"` leaves them out, and `"whole"` is only for a person who asks for it. Afterwards read `notes`
in the answer and tell them: they say what was not scanned. If a side is missing that matters, scan it first. Pass nothing on
yourself: give the person the `folder` or `file`, unless they told you who gets it. Ask the person what the thing is for and
which sizes have to fit something else, and give their answer as `"about": "..."`, with what touched the part and was cut away.
If you build it yourself, read the pack's `README.md` and follow it.

## What these tools cannot do

- Move the scanner, focus, or tell what is outside its view. Only the person can.
- Make a solid with exact faces (STEP): `model.pack` prepares that for a CAD program. Or put back a shape that was never scanned.
- Undo `scan.refine` or `scan.back`; hence the copy.
- Correct a measure by scaling. If straight things come out bent or known measures are off by the same share
  everywhere, tell the person and offer `calibration.check`. If the board is not at hand, `calibration.sheet`
  saves a sheet to print at 100 % and lay flat.
- Open projects of scanning programs other than EXStar, or change one: `exstar.save` always makes a new one.

## Report

Say what was scanned, how many frames, how it was judged with the numbers, what is missing or filled
in, and the files with their full names. If a check was not made or did not pass, say that first.
