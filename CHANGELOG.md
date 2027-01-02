# Changes

## 0.6.18 (2 January 2027)

- The tools that edit the mesh are in the tab Mesh, beside Make Mesh. The tab Edit is gone.
- Each tool for the mesh has a small card of its own, with what to do, its settings and its button, and says that it works on
  the mesh. Until now one long card had them all. What you set for a tool stays while the program runs.
- A tool that changes the mesh does it when you press Apply in its card, no longer at the press of its button in the toolbar.
  Delete, Erase and Fill, Undo and Redo work at once, as before, and so do the second press of Bridge and a press on the
  mark of a problem, which repairs that one.
- What is chosen, and what you can do with it, shows only while something is chosen.
- Remove Loose Bits takes away all small pieces that float beside the object in one press, and says how many went. For agents:
  `mesh.remove_loose`.
- Push, Scale and Pieces have buttons. Smooth, Flatten and Push can be painted on.
- In a narrow window the buttons you need most stay in the toolbar of the tab Mesh. The others are in the menu of their group.
- Each button brings its own panel in sight, whatever was open before, and closes it only when that is the one you see.
  Until now some buttons seemed to do nothing.
- Cut Flat stays where you put it while you do something else.
- When Put in Place finds no better place, it says so, and no longer that the scans lie as well as they can.
- New Scan asks before it leaves a scan that could not be saved. Until now it was refused.
- Keep Box needs one press, not two, to lay a new box after the scan was moved.
- The File menu is short: what opens, saves and sends is in menus of its own, **Open**, **Save mesh as**, **Save points as**
  and **Send to**. In the toolbar the picture of Save saves at once, and the word under it opens the same menus. All keys
  are as they were, and the search says where a command is, such as File › Save mesh as › STL.
- Move and Turn shows a handle on the scan: drag an arrow to move it along X, Y or Z, a square to move it in a plane, and a
  ring to turn it. The numbers in the card go along, and beside the pointer it says how far. Hold Ctrl for whole mm and steps
  of 15°; Esc puts it back. Each drag is one step for Undo.
- What you type into Move and Turn is shown on the scan at once, and done with Apply.
- Move and Turn and Axes have a card each. The zero point is with the axes.
- The card names the last step, such as "Moved 12 mm along x".
- In the question before a pack, Ask the Assistant has the agent you chose write what the part is and which sizes have to
  fit. It gets a picture of the scan as you see it, its sizes and what you wrote. Its text comes after yours, for you to read
  and change; nothing is packed by that. You can answer back in the Assistant panel and press Use It for the Pack there.
- What you type in that question, and in Your own instructions for the Assistant, begins at the top of the field.
- When something cannot be saved, the message has the way on beside it: Try Again, which asks anew for the place of a file,
  Free Up Space, Open Folder, or Save Model. It stays for a minute instead of ten seconds.
- Opening something else while a part of the scan cannot be written to the disk asks whether to leave the scan, and then
  opens it. Until now it was refused, and you had to press New Scan first and open the other scan again. The question has
  Save Model in it, too.
- A mesh that the disk did not take when it was made is saved by itself once there is room, with the edits made since. Until
  now it was lost when the scan was closed, without a question, and Save Project asked you to make it again, which gave up its
  edits. Opened again, those edits are in the mesh and cannot be undone any more. Add Another Scan waits for it, too.
- A pack for an agent and a GLB wait for the last frames of a scan. When the disk lacks some of them, they are made without
  photos and say why; the last photos could be missing without a word. The report card says then that the frames cannot be
  counted.
- The page in the browser asks before it leaves a scan that the disk does not take. Until now it could only refuse.
- When a file cannot be written, the window says why in plain words, such as that another program has it open.
- While you scan, the model shows where another pass is needed. Orange was seen too little: too seldom, from too far away or
  too flat. It goes away as you scan. Striped red is the inside of the surface, which you see where nothing was scanned
  yet, such as the far side of a thing. Only the object is marked, not the table or the room. Missing, beside Find Gaps, and
  Preferences turn it off.
- While scanning, the program says when a side is seen too flat to measure ("Go lower", "Go round to it"), and the window shows
  the hints that only the web page showed.
- A mesh of the type Watertight is a full, smooth body also when only one side was scanned. Where nothing was scanned the
  surface goes on the way the scan bends, so a bottle comes out round, where it was closed with large flat triangles. What
  ends at the table stands flat there. The program says how much of it was not scanned, and that is red in the colours of how
  well it was seen. It works for large things as well, which keep their detail where they were scanned.
- Make Printable fills an open back the same way, where it made it hollow, and gives a flat foot also to what was scanned from
  one side only.
- For finding out why a scan has no depth somewhere, its infrared pictures can be kept: `EINSTAR_KEEP_INFRARED` names the
  folder. `einstar-probe --missing-depth` then shows where depth is missing, and why. Both are described in the guide. Nothing
  is kept unless you ask for it.
- `EINSTAR_DEPTH_LEAN=1` compares the two infrared pictures also the way a surface looks that falls away upwards or downwards,
  such as the side of a thing that is looked down on from steeply above. Off unless you ask for it, while it is being tried.
- The outlines of the gaps, in the window and in a pack for an agent, lie where the gaps are. Until now they were somewhere else
  as soon as the scan had been moved or turned.
- The report card says what was measured and no more. A tick stands only where a number makes it good; a dash stands for a plain
  fact. For a closed mesh it says how much of the surface is filled in, not scanned, and on which sides.
- The photos in a pack for an agent are first those of what was scanned. Beside each that also shows places that were only filled in
  lies a picture of where they are, and the pack says how large a share of the photo was scanned.
- A pack for an agent says how to use it, and no longer judges the scan: what each file and number is, which numbers come from
  fitted shapes and which from the mesh, and where there is no size to take. The points of what was filled in are in a file of
  their own, so that a part is only checked against what was scanned.
- With `EINSTAR_FOLLOW_GAPS=1`, which is still being tried and off otherwise, Refine also finds places again by the stickers
  that were saved with a scan, and a frame it is not sure enough of no longer gets into the model.
- In the black and white themes the line of a menu under the pointer no longer disappears: its words stay, with a frame around
  them. The marks of what is chosen in a menu can be seen there too. Solarized Dark and SolidCraft 95 have
  the frame as well, since the line has the colour of the menu there.

## 0.6.17 (2 January 2027)

- Joining two scans by three marked places refuses places where the object would be in the new scan twice, as when it
  was moved on the table between the two scans and the places were marked on the table. Put in Place takes such places
  as before, since nothing is joined there.
- Make Mesh makes the mesh again without asking, also when the old one was edited: its edits go with it. Until now it asked,
  and after the points had changed it could refuse with "those edits would be lost" and leave no way to make a mesh at all.
  It still asks where the edits could not be read, as opening the scan again may bring them back.
- Draw Around, among the mesh tools, chooses all that is inside the outline, also what lies behind: "Right through" is
  ticked for it from the start. Until now it took only what could be seen, and left the rest. Paint still takes what you see.
- Put in Place no longer takes a place that was given to it when only the two tables lie on each other there, as 0.6.16 did.
- Add Another Scan looks for the place the same way as Put in Place. It finds more and asks less.
- Fit All Together leaves an object where it lies on itself when it was moved among its tags. Until now what stood around pulled
  it aside.
- Only what went wrong has the red dot. News such as "All 3 scans fit together well" has a plain one, and what should be
  looked at, such as "It fits roughly", a yellow one. For agents: `message_mark` beside `message` in the state.
- The phone or tracker on the scanner has a page in Preferences: to switch it on and off, to see how it stands, and to forget how
  it sits. Listening to the network is a switch of its own, which asks first and goes off when the program is closed.
- A phone or tracker on the scanner: the program now also finds out how it sits when you only circle the object at the same
  distance. Until now it asked for more turning, or got the place wrong by some centimetres. And when the device has found
  itself anew after a while without a good place, its old place is no longer used.
- The Assistant asks you before it lets others on the network send places for the phone or tracker, also with "Do everything".
  Until now it did not ask there, and otherwise asked with the wrong words.
- The first box of Keep Box holds all of the object, also a narrow part such as a post, which it cut off until now. It is
  rather too large than too small: drag its sides to where you want them. With Hide Table first it begins close to the object.
- The box of Keep Box and the height of Cut Below are taken away, and the window says so, also when the program has levelled the
  scan anew. Until now only when you had moved it yourself.
- Search finds more that is only in a card, not in the toolbar: Make Datum, Line Up Scan, Lay Design on Datums and Undo
  Line Up in Features, and Split into Pieces, Save Chosen Part and Keep Only the Chosen Part in Edit.
- Search puts the likeliest button first for plain words such as "print", "wall thickness", "crop" and "align".
- Line Up Scan and Lay Design on Datums take short holes, such as the screw holes of a plate. Name the face they stand on
  as a datum before them: it gives the direction, and the hole only its place. Until now they were refused.
- Delete Unmeasured Shapes keeps the shapes that are datums, and says how many.
- A shape found with Find All stays the same one when a scan is opened again, refined or meshed. Until now a small hole
  could become the post beside it, under its old name, and a face could be told as not found. What is no longer like the
  shape it was is now told as not found: a table after Hide Table does not become the thin sheet that lay on it, nor a hole
  the wider one above it. Shapes that have changed already stay so, and shapes that were not found in an older version stay
  not found: delete them, and press Find All or lay them again.

## 0.6.16 (2 January 2027)

- Finish no longer gives up edits of the mesh that were made after its card was last open: making the mesh anew is
  unticked then, until you tick it beside the words that the edits go.
- In the tab DFM the question before saving, and what Check and Make Printable say, are no longer left under the card of
  Cut Flat.
- A mesh of the type Watertight goes smoothly across what was not scanned, where it often ran through itself until now.
  Where only one side was scanned, or the thing is so large that detail would be lost, it is closed as before, and the
  program says so.
- What Make Printable makes is as smooth to look at as the scan, and has fewer triangles. Until now it had small pits.
- The box of Keep Box, and the height of Cut Below, stay as you set them while you do something else: use another tool, look
  at the mesh, refine, or open Finish. They come back after it, or when you press their button again. Until now they were
  gone without a word. Only when the scan itself was moved the box is taken away, and the window says so.
- The round handles of the box and of Look Inside no longer jump when they are pressed while the window draws slowly.
- After Put in Place and Fit All Together, the message that all fits well no longer has the red dot of something that
  went wrong.
- Pack for an Agent asks what the part is for and which sizes have to fit something else, before it is made. The agent reads
  that first. It can be left empty, and stays there for the next pack of the same scan.
- Put in Place notices when an object was moved among its numbered tags or stickers between two scans, however far. It then asks
  whether the object is to lie on itself or the tags on each other, and says what each way is right for. Until now a far move
  went unnoticed and the object stood there twice.
- Ways to choose from that slide into one another are shown only once.
- Finish says when the edits of the mesh could not be read, and leaves Mesh unticked then. Ticked all the same, it makes
  the mesh anew.
- Bringing a scan into a project gives way to whatever button is pressed next. Until now that button seemed to do nothing.

## 0.6.15 (2 January 2027)

- Closing with Enter keeps the program running when the disk has not taken the last part of the scan, so that it is not lost.
- Finish does not make the mesh anew when its edits could not be read; Make Mesh asks about that.
- The question about a mesh's edits no longer stays open behind another tab, where it hid the buttons of other tools.
- Finish and the report card look whether a side of the object was taken for the table also when you have moved the scan.
  Before, Finish hid all that was under such a side once you had pressed Centre.
- After a move was undone and the program has then levelled the scan anew, Redo is gone: it put the scan in the wrong place.
- Search finds the newer buttons by more words: "rotate", "origin", "axis", "floating points". A button whose name you
  type comes first.
- What is new has one button, Close.
- Small Pieces and Noise bring up the panel with Delete, also while Move and Turn or Finish is open. Until now only the
  marks appeared.
- No name in the toolbar is cut in a narrow window, such as "Move and T…". What has no room is in the menu of its group.
- What is new and the search show a scroll bar when there is more to see.
- Compare takes a scan of one detail of a much larger model. Until now it mostly said that the model would fit just as
  well a little aside.
- Datums, in Features: choose up to three measured shapes as A, B and C of a drawing, such as the bottom and two holes.
  Line Up Scan turns and moves the scan so that they lie on X, Y and Z, with the zero point where they meet. Undo Line
  Up takes it back. The datums are kept with the scan. For agents: `shape.datums` and `scan.align`.
- Lay Design on Datums lays a STEP file or a SolidCraft design on those shapes instead of fitting all of it, so that the
  colours of Compare show what is off as seen from the datums. For agents: `compare.datums`.
- Show Walls, in the tab DFM, shows how thick the walls are as colours on the mesh, from dark red where they are too thin
  to pale where they are thick enough. For agents: `mesh.show_walls`.
- Cut Flat, in the same tab, cuts the mesh along a plane, which is dragged in the 3D view, and closes it there with a flat
  face. It can be undone.
- The tab DFM remembers for the next time how you print and which numbers you chose.
- Make Mesh asks first when the edited mesh of the scan could not be read, and can make it anyway. A second press on the
  button no longer counts as yes.
- Closing: Enter in the question before the end now ends the program. Until now it put the window down to the taskbar, and
  the program went on. Only when a scan is not saved or a calibration runs is Enter still Keep Running.
- The first card in Scanning says to press Scan, which does all of it, also for a recording. That a recording has ended is
  no longer shown as an error.
- Finish tells what holes that are left mean: nothing for looking and measuring, and Make Printable for a print.
- New, and off unless switched on: a phone or a tracker fixed to the scanner can say roughly where it is, which helps to
  find the place again after it was lost. What the scanner sees still decides. An agent switches it on; docs/addon.md
  tells how. It was tried with simulated places only, on recorded scans, not yet with a real phone or tracker.
- Make Printable no longer puts back what was cut off just above the table, as with Cut Below.
- A pack for an agent of a mesh that was made larger or smaller has one size throughout: the shapes, distances, dimensions and
  gaps in it, and the places its photos were taken from, fit the mesh. It says how to get back to the size of the real thing.
- A pack for an agent is no longer made of two states of a scan when the scan is moved while the pack is being made. It says so,
  and nothing is saved.
- Refine no longer puts a lost frame where the shape could slide along, when nothing in its picture confirms the place and
  it does not agree almost everywhere. Many of those lay more than a centimetre off.

## 0.6.14 (2 January 2027)

- A lasso drawn as a straight stroke no longer fills the whole view with its colour.
- In a very narrow window the title bar leaves out the version and the program's name; they lay over the open tabs.
- The button that starts Finish stands above the list of steps, where it is seen without scrolling.
- The menus to save say "Save points as PLY" and "Save a project for EXStar", no longer "Save as Points as PLY".
- Finish is off while another scan is being added: pressing it then did nothing.
- The Assistant's suggestions are in sight also in a low window: once an agent is chosen, the list of the others is folded.
- In the 1-bit themes what you wrote to the Assistant has a frame around it.
- In the 1-bit themes the round mark above the Assistant's introduction can be seen.
- Repair All, among the mesh tools, finds what is wrong with the mesh and mends it in one step: bad spots, tiny holes and
  small loose bits. It says what it did and marks what is left.
- Pieces, in the card of the Edit tab, lists the loose pieces of the mesh with their size. Press one to choose it, then save
  it as a file of its own or keep only that one. Any other chosen part can be saved by itself, too.
- Thicken makes the wall thinner where a narrow bend has no room for it, and says by how much. Far fewer walls run through
  themselves, and the places where one still does are marked.
- 3MF files have the colours of the scan.
- Colour photos lie right on a mesh that was made larger or smaller, also when the scan was moved or turned afterwards.
- When the disk does not take a part of a scan, above all because it is full, scanning pauses at once, and the window says what
  to do. Nothing is lost: what was refused stays in the memory and is written by itself as soon as there is space, and the
  scan goes on in the same place. The same holds for cuts and settings. A disk that was unplugged and comes back is
  written to again, too. New Scan and closing the program ask before they leave such a scan without its last part.
- A project file, a copy, a joined scan or a save for EXStar is refused as long as a part of the scan is not on the disk. Until
  now they could lack it. A scan with a damaged beginning is not packed into a file that could not be opened again.
- The window says once that Windows opens `.escan` files with this program. Nothing is told to Windows from a temporary or a
  build folder. After you moved the program, start it once at its new place, and the files open there.
- Windows lists these files as `Escan.Project` now. The entry `EinstarScan.Project` of 0.6.9 and 0.6.10 is removed by itself
  when this version starts.
- Why a file could not be read or written is said in English first; what Windows says about it follows in brackets.
- Find All in Features finds large faces that are bent a little, such as a sheet of paper on a stand, and is much faster
  there. Each flat face tells how flat it is, such as "flat to 0.88 mm".
- Find All no longer takes a thin thing that is bent for a round post, and says it plainly when it found nothing at all.
- A tab DFM in Processing, for 3D printing. Make Printable makes one closed body of the mesh instead of covering its holes:
  the new surface lies on the scanned one, goes smoothly across what was not scanned, never runs through itself, and stands
  on a flat foot at the height of the table. It tells how much was made up, moved or left out, and Undo takes it back.
- Check, in the same tab, tells whether the mesh can be printed: closed, one piece, nothing through itself, walls thick
  enough, something flat to stand on, with the size, the volume and the places that are too thin. 3MF or STL is saved from
  there, and it asks first when the mesh is not ready.
- The tab knows the usual numbers for printing with filament, resin or powder: how thin a wall and how narrow a gap may
  be, whether a hollow needs openings, and how much hangs over. They are guides, and each can be changed.
- For agents: `mesh.cut_flat` cuts the mesh along a plane and closes the cut with a flat end, and `mesh.mirror` puts the
  mirrored other half in place of what is behind a plane. Both can be undone. Their buttons come later.
- Finish tells when it was stopped that the copy of the scan stays, and under which name.
- Pack for an Agent finds the flat faces, holes and round posts by itself when you have laid no shapes, so that whoever gets it
  has sizes to work with. Shapes you laid are taken as they are.
- It also has the report card of the scan in it, and says which faces are bent instead of flat and on which sides
  the surface is open, such as underneath.
- The pack gives the size along the part's own sides, also when it stood at an angle, the flat faces along them, and evenly
  spread points to check a rebuilt part with. Agents can pass on in your words what the part is for.
- A pack says so when the mesh in it was made larger or smaller than what was scanned.
- While the pack waits for gaps to be found, it shows in the window and can be cancelled.
- When the Assistant cannot reach Anthropic, `program.log` has the reason.
- Stickers and numbered tags are found with the colour light off, too: then the left infrared picture shows them. They
  hold the scan, are shown, and are saved with it, as with the light on. The colour light still finds more of them, so
  leave it on where you need every one. Scans made with the light off before this version have none.
- Fit All Together closes a big ring. When many scans go round something, the last one could lie so far from the first
  that the two were not seen to meet. A gap stayed there, and the message still said that all fits well.
- Putting a scan in place asks less. Where all the ways that seem to fit lead to the same place, it goes there at once.
  The place is also more exact, as all around the object counts where nothing was moved.
- When the edited mesh of a scan cannot be read just then, the program says so and keeps the edits. Until now a new mesh
  took their place without a word.
- Keep Box, beside Cut, for a scan with much of the room round the object: a box lies round what was seen best, turned as
  that lies. Drag the round handles on its sides, or turn it. What is outside is red, and goes with Cut outside. Cut Below
  does the same with a height alone. Undo Cut brings it back. Versions before this one do not know these cuts, and show
  what they took away.

## 0.6.13 (2 January 2027)

- Search finds every button, tab, setting and command by a few words: press Ctrl+K or the field in the title bar, type
  "smooth", "hole" or "stl", and choose with the arrows and Enter. Each line says in which workspace and tab it is and
  which key it has. The tab opens and the button is pressed. What cannot be used now is grey and says why. Commands
  without a button, such as Copy the Scan, ask for what they need.
- Preferences, Mouse and keys, shows every key by the workspace it works in.
- What is new, in the File menu, tells what each version brought, and marks those that came since you last looked.
- The icons keep their whole shape in the 1-bit themes: light areas that vanished there now have an outline.
- After Make One Scan the program no longer tells you to press Refine: that can also move frames that lie well. It sends
  you to the Report Card first. The message no longer looks as if something had gone wrong.
- Each release has a second download to try the program without a scanner: a made-up part, recorded, that you scan,
  finish and compare with its drawing.
- A flat side of the object is no longer taken for the table, which made Hide Table take away most of the object. Only
  what something stands on counts as a table, with next to nothing below it, and where it reaches beyond what stands on
  it. Otherwise there is no table, and Hide Table says so. Scans saved with a wrong one come right when they are opened;
  under a cut the scan stays as it stood.
- Undo beside a step takes back what the agent did there, not what you changed while it worked.
- "Do everything" says what it does: it asks only before it deletes a scan or a project. Until now it said that it never
  asks.
- Noise, beside Small Pieces, finds points that stick out of the surface around them and were seen little. They get a
  dot each, so that you see what goes before you press Delete; Undo Cut brings them back. "Sticks out over" says by how
  much. Edges of the object stay. Do it after Refine, which moves the points, so that some would show again.
- Centre, move, turn and square a scan, set the zero point, and put it back: in Processing, under Points, in the group Position.
  Move and Turn opens a card with the numbers. The assistant and other agents can do it, too. Centring brings the middle of what is left after cuts over zero and stands it at height 0.
  Measures, cuts, the mesh with its edits, a comparison and saved files all follow. It is quick, kept with the scan, and
  can be undone step by step, also after opening the scan again.
- Set the axes of a scan: press a flat face and it becomes the bottom, top, front, back, left or right, or press a cylinder or the
  two ends of an edge that should lie along X, Y or Z.
- EXStar projects are still saved as they were scanned.

## 0.6.12 (2 January 2027)

- Scans of a project lie where they belong in the picture also when they were never opened there. Until now such a scan
  could be drawn far from the others, though its place was right.
- Fit All Together works for two scans, too. It often brings them closer together than Put in Place alone.
- Make One Scan makes one new scan of all scans of a project that are in place, and Make Mesh then one mesh of it. What
  was cut away in them stays away, and the scans themselves stay as they are.
- The Assistant suggests what to begin with, fitting what is open: what is wrong with this scan, clean it up and make a
  mesh, make it ready for printing, measure the hole you look at. One press asks it.
- An answer of the Assistant can name a place on the scan as a link: press it, and the view turns there and puts a ring
  around it.
- What the Assistant cut away or changed on the mesh has an Undo beside its step. It is told what you took back.
- What the Assistant saved has a Show beside its step, which opens the folder it is in.
- Tables and long lines in an answer fit the panel, however narrow it is.
- Compare no longer refuses a model that lies well on the scan, such as a mesh made from that very scan. It had found
  the right place and judged it by another one.
- Depth is finer: every pixel is compared a second time, starting from what was found around it. On a printed sheet the
  points scatter by more than a quarter less, on black print by nearly half, and far fewer are badly off.
- `--check-depth` says in plain words how good the depth is, from captured pictures of anything flat: how far the points
  scatter, how much is missing, and whether something flat comes out flat.
- Inside the program, a scanner is now one part that can be exchanged. Besides the Einstar there is a second one: a
  recording of any camera that makes depth, as a folder of pictures with a list (`stream.json`). `--live --replay FOLDER`
  scans from it, as if the camera were connected. What belongs into the list stands at the top of `stream.rs`.
- Closing the program no longer warns that cuts come back: they are kept with the scan. The About page names the file
  the notices are in.

## 0.6.11 (2 January 2027)

- The name of each group in the toolbar opens its menu, as its arrow says; until now nothing happened. In a narrow
  window what has no room as a button, such as Side and Reset Layout, was out of reach.
- Pack for an Agent, beside Open in SolidCraft: a folder that an AI agent without this program understands by itself. In it
  are the mesh with fewer triangles, the shapes and dimensions you measured as numbers, cross-sections (DXF), views from all
  sides, up to 16 of the colour photos, where the scan is not to be trusted, and a text that explains it all. Choose For CAD
  and the text also says how to build the part again as a real CAD model. The scan stays as it is.
  The same is there as one ZIP file, to pass on.
- The photos in it are cropped to the object, but what stood right behind it can still show. You can leave them out.
- Finish, beside Scan and at the start of Processing, goes from the scan to a finished mesh in one press. It shows a list:
  refine, hide the table, delete small pieces, make the mesh, check it, and save a file if you tick that. Each says what it
  does. They are done one after the other and can be stopped. Before refining, which cannot be undone, the scan is kept as
  a copy. At the end stands what was done and how good the scan is.
- A report card for a scan, in Inspection under Measure: what was covered and where gaps are, how fine it is, whether all
  frames found their place, colours, whether the mesh is closed, and the size. Each line has a mark, and a press on it goes
  to what helps. Agents have the same card as `model.report`.

## 0.6.10 (2 January 2027)

- A panel with more in it than fits shows its scroll bar all the time, not only under the pointer.
- The buttons over the 3D view, at its foot and those of Cut, step aside for a floating panel. Where there is no room
  beside it, those at the foot go; the tab View and the navigator have them as well.
- Comparing with a model and adding a scan take your presses on the model also while their panel is folded or closed.
  The panel opens by itself when it is time to press.
- Find Problems brings what it found into sight in the Edit panel, and Bridge does so with its settings.
- No word is cut in the names of the buttons in the tab Edit, and the line at the bottom leaves out its hint on the
  mouse before what it says of the scan has no room.
- The list under Add Scan says in which project a scan is, as copies of a scan have the same name.
- Find All in Features looks for the flat faces, holes and round posts of a scan by itself, the largest first. What it is
  not sure of it leaves out. For agents: `shape.find`.
- Features knows the design: while a scan is compared with a STEP file or a SolidCraft design, each shape tells the size it
  should have and how far it is off. A dimension takes its size from there if you type only the tolerance.
- The names and sizes on the model in Features no longer cover each other where many shapes lie close together.

## 0.6.9 (2 January 2027)

- Project files (`.escan`) are in the window now: File > Save project as… and Open a project file…, the tile Project file
  on the start page, or drop one on the window. If the project is here already, the window asks whether to open it as it
  is here or as a second one.
- A double click on a project file opens it in this program, in the window that is open already if there is one. The program
  tells Windows so when its window starts, for your user account only; Preferences > Files switches it off.
- Saving a project as a file failed without saying so in 0.6.7 and 0.6.8 when a part of a scan could not be read, or had never been
  saved on the disk: that part was left out. Now there is no file then, the answer names the part, and an older file of that
  name stays. Opening a file that lacks a part of a scan is refused, and the message names the part.
- Still open, and to be mended next: when the computer could not write the last frame or the last cut of a scan to the disk
  (a full disk, above all), the window does not say so yet, and a project file, a copy or a save for EXStar made afterwards
  can lack it. Keep room on the disk, and until this is mended do not treat a `.escan` file as the only copy of a scan.
- Damaged or made-up project files can no longer fill the memory or keep the program busy for hours.
- Project files no longer carry the name of this program as the name of their format. Those saved with 0.6.7 and 0.6.8 open as before.
- [docs/format.md](docs/format.md) says what is in a project file, for programs that want to read or write one.
- The dimensions and shapes measured on a scan are in the PDF report of its comparison, each dimension with OK or Not OK.
- Features has Save PDF beside Save CSV: the dimensions and shapes as pages to print, without a comparison.
- Undo Places takes back the last Put in Place, Fit All Together or Take out of its place.
- Put in Place waits until the question how two scans fit together is answered.
- The start page and the tabs show the names you gave to scans and projects.
- Cut can take Only What Is Seen: the surface in front goes, and what lies behind it stays. Agents give `only_seen` to
  `model.cut`. A scan cut that way shows more cut away in older versions, which do not know it and cut all the way through.
- In a narrow window the shapes of the Cut tool go on in a second row.
- The tab View has Parallel: the model without perspective, as in a drawing, so that equal lengths look equally long
  wherever they are. It is also in the Preferences, under Appearance, and stays as it was set.
- Look Inside in the same tab hides half of the model, across X, Y or Z, to see what is in it. A round handle on the model
  moves the place; surfaces seen from behind are orange. Nothing is cut from the scan.
- A model shown whole stands in the middle of the room between the ribbon and the panels; its top was under the ribbon
  in small windows.
- An empty scan shows the table's grid with its axes from the start, no blank view, and a line in the middle says what
  comes next. Both make room as soon as the scanner sees something.

## 0.6.8 (2 January 2027)

- The tab Edit keeps its tools when it is opened while the points are shown. Until now the toolbar went back to Mesh.
- Cut has a brush, for scraps: paint over them and press Enter. `[` and `]` make it narrower and wider. It takes only what
  is that near to the surface, nothing behind it. Agents give `strokes` to `model.cut` for the same.
- The PDF report of a comparison has a second page with the places that are too far off: how far, how large, where.
- The assistant has a column of its own at the edge of the window, as high as the window and as wide as you drag it; the
  live pictures stand beside it in their full size. It comes back as wide as it was. An arrangement from 0.6.3, where it
  stood under the pictures, is changed by itself; everything else in it stays.
- Each picture is placed in less time while scanning with 0.5 mm detail.
- A mesh of the type Open, cleaned now loses its loose bits, too, and its ragged edges are tidied. What was left out is
  told when it is more than crumbs. New meshes begin with this type.
- Fit All Together lays all scans of a project that are in place on each other at once, from three on. Small errors no
  longer add up from one scan to the next round something big. It says how well they fit and which one fits worst.

## 0.6.7 (2 January 2027)

- In Features, the small line under a shape or dimension is no longer cut off. Where less than half of the way round
  was scanned, it says so first; rest the mouse on a row for all of it.
- For agents: a search such as "save as stl file" finds the command for it again; words that few commands have now count
  for more than words that many have.
- A whole project, or a scan that is in none, can be saved as one file (`.escan`) and opened on another computer: all
  frames, cuts, meshes and edits, and where each scan lies. It is an ordinary ZIP, so anyone can look inside. Opening a
  file again opens the project that is here, with the work done since, and makes no second copy. So far for agents
  only: `project.save_file`, `project.open_file` and `project.file_info`. Such a file holds the photos taken while scanning,
  with whatever stood around the object.
- Scale in the Edit card makes the whole mesh larger or smaller by a percentage; the middle of its foot stays in place.
  Agents can also give a percentage for each direction, or the length one side should have.
- Remove Spikes says so when nothing sticks out.

## 0.6.6 (2 January 2027)

- Cut has more shapes: lasso, rectangle, circle, and polygon by pressing its corners. They stand over the 3D view while
  the tool is in hand, and the mesh's Draw Around has them too.
- A cut waits until you press Enter or Cut, so you can look at it from other sides first. The outline stays on the model
  while the view turns; Esc drops it. Keep Inside cuts away all that is outside of the outline.
- The view turns while you cut: by dragging with the right button, with the left one between the corners of a polygon or
  with Alt held, and with a 3D mouse.
- The model to compare with can be a STEP file or a SolidCraft design, if SolidCraft is installed on this computer. It
  works on a copy, and what takes long can be stopped.
- Save for EXStar can save anywhere, also into EXStar's own folder, beside the projects there.
- Put in Place looks for numbered tags, plain stickers or surfaces alone, if you choose so in the menu of a scan. It says
  by what the place was found and how well it fits; the tip of the scan's row keeps that.
- Small scans of a project are shown together also where little memory of the graphics card is free. If one cannot be
  shown, the window says which and why, and tries again when there is room.

## 0.6.5 (2 January 2027)

- A floating panel shows its whole title and what is in it, also when that is little, and grows with it. A panel let go
  where it stood stays docked. The navigator steps aside for floating panels.
- Inspection has a new tab, Features: shapes fitted to the scan. Press a hole, a shaft, a face or a ball, and a cylinder,
  plane, sphere or cone is laid through all of that surface: its diameter, place and direction, on how many points it
  rests, how far they scatter, and how much of it was seen. They stay with the scan, which itself does not change.
- Dimensions between those shapes, as on a drawing: distance, angle, diameter, flatness, roundness and cylindricity,
  with the size it should have and a tolerance. Each says right, wrong, or too close for this scanner to tell. All of
  them can be saved as a table for spreadsheets (CSV).
- Mesh tools in Processing, under Edit, in the group Surface: Smooth, Flatten, Fewer, More and Even triangles, Remove
  Spikes and Sharpen work on what is chosen, or on the whole mesh when nothing is. Each is one step of Undo.
- The brush can do more than choose: it smooths, flattens or pushes the surface under it. Area can also take what is
  flat, what reaches to an edge, or what has one colour.
- Thicken gives an open surface a wall, Hollow makes a closed mesh hollow with a wall you set, and Turn Over turns a
  surface that faces the wrong way. They are in the Edit card.
- Undo and Redo of the mesh bring back what was chosen.

## 0.6.4 (2 January 2027)

- The tab View looks at the model from the top, the front or the side with one press, shows or hides the lines on the
  table, and changes the background and the navigator right there. What is about the scanner stands there only in Scanning.
- The tab Setup opens with the list of stickers and tags. The sheets to print, with numbered tags or with the dots to
  calibrate, have buttons of their own.
- Find Gaps finds large gaps, such as a side of the object that was not scanned, also where they reach down to the table.
  The largest comes first: "Large gap on the far side. Go over that side again".
- It looks only at the object you pointed the scanner at most, and no longer at the table around it.
- The gaps are also shown on a finished mesh. Until now nothing appeared there.
- For agents: each gap of `scan.advice` says whether it is `large`.

## 0.6.3 (2 January 2027)

- Every card is a panel now: drag it by its header, dock it left or right, let it float, join several as tabs, fold
  or close it. View > Panels brings a closed one back, and Reset Layout puts all of them where they were. The
  arrangement is kept.
- The card Mesh begins with the type of mesh, in three large choices: Open, where holes stay as they were scanned; Open,
  cleaned, where small holes are filled; and Watertight, one closed surface. They take the place of "Holes" and of
  "Closed, for 3D printing". The web page has the same three.

## 0.6.2 (2 January 2027)

- Small pieces of the points that lie apart, lone points among them, can be found and deleted before a mesh is made:
  press Small Pieces in Processing, under Points. Each gets a ring, so that you see what goes. "Small is under" says how
  large they may be. Undo Cut brings them back, and they stay away when the scan is opened again. Look once more
  after Refine: it moves the points a little, which can leave new ones.
- Open in SolidCraft, beside Save in Processing and Inspection and in the Save menu: saves the mesh, or the points while there
  is no mesh, into the folder exports and opens the file there as a new design, in mm and lying as it does here. If
  SolidCraft is open already, its window takes the file. Agents have it as `model.to_solidcraft`.
- A comparison lists the places that are too far off, the worst first: how far, how many mm across. They have their
  numbers on the scan. Agents get the same list, with where each place is and which way it faces.
- Assistant: what can be chosen about the agent takes one row, so the conversation has more room. Model and effort stand
  there; the rest is under More, which names what is switched on. A line marks where the conversation begins.

## 0.6.1 (2 January 2027)

- After "Lost", a scan with 0.5 mm detail finds its place again about as soon as one with 1 mm.
- Inspection has a tab Compare with a card: choose a model of how the thing should be, and the scan shows in colours how far off
  it is, with the numbers and the scale beside it. Where the program is not sure how the model lies, it asks which way is
  right, or for the same places on both. The report (PDF) is saved from there.
- For agents: `window.view` turns your own view to a side or a spot of the model, so that the assistant can show you
  what it means. It is refused while you scan. `calibration.sheet` saves the printed calibration board.
- What Find Gaps says is in plainer words, and when none is found it says why what you still see open is not marked.
- A colour of your own behind the model: Preferences, Appearance, 3D view. The grid and the lines in the view stay
  visible on it.
- Themes from files: import one that SolidCraft saved, by choosing it, dropping it on the page or with Ctrl+V; export
  any theme as a file, and remove imported ones with a right click on them.
- The icons show in the two 1-bit themes.
- A scan that reaches beyond the sides of its grid keeps its detail, also after it was opened once with too little
  free memory on the graphics card.
- Closing the program while it goes back to the old model, after a cancelled Refine or an export for EXStar, no
  longer loses what was cut away meanwhile.
- When another program fills the graphics card for a moment only, the model keeps its detail.
- Making a mesh without the table needs much less memory on the graphics card, so a fine mesh of a larger object fits.
- Going back and forth between the points and the mesh is quicker.
- Find Gaps marks only gaps in the object that the scanner never really looked into, each with a line along its own
  edge instead of a large circle. Openings the object has itself, and places that stay empty although they were
  scanned often, are left alone; so are loose scraps, gaps so small that Mesh closes them, and the edges of your
  cuts.
- Places seen from too far away, at a slant or briefly are no longer marked. The colours
  under Scan quality show them.
- For agents: `scan.advice` gives the `edge` of each gap and no longer a `kind`.
- Assistant: "Attach view" is grey while there is no model to take a picture of, and says so.
- Several projects can be open, each in a tab at the top. Choosing a tab opens it with the scan that was open in it last;
  closing one deletes nothing. With "Open the last scan again" the tabs are there again after a restart.
- Put in Place finds where a scan lies in its project, by numbered tags, stickers or its shape, so that all of them are
  seen together as one. Where it is not sure it asks, as Add Scan does. Nothing in the scans changes.
- An EXStar project with several scans opens as a project with as many, which lie together as they do in EXStar. Until now
  they became one scan. The other way, Save for EXStar in the menu of a project saves all its scans that are in place.
- The other scans of a project are shown beside the open one. The eye at the end of a row hides one.

## 0.6.0 (1 January 2027)

- The toolbar works like SolidCraft's. The large button at its left shows the workspace and opens the list of the three,
  with what each is for. Beside it are tabs, each with its own buttons in groups: Scan, Setup and View in Scanning;
  Points, Mesh, Edit and View in Processing; Measure and View in Inspection.
- Three workspaces. Scanning has all that belongs to the scanner. Processing goes from the points to
  the finished mesh: refine, add another scan, cut away, make the mesh, save. Inspection shows the result and measures it,
  and changes nothing. Switching the scanner on goes to Scanning; the other two turn the lights off. The web page has the
  same three.
- The card Project shows the points and the mesh of the open scan under it. A press shows the one or the other.
- The Save button has every kind of file, with a reason beside those that need a mesh first. The points can be saved
  alone, without a surface.
- Measure has a card: besides the distance between two points it shows the size, the surface and, for a closed mesh, the
  volume. A cross-section cuts the model with a flat plane, shows the outline with its lengths, and saves it as a DXF
  drawing for CAD programs.
- A page to begin with: a new scan, a saved scan or an EXStar project to open, and the last scans with a small
  picture, date and size. It comes when the program starts without a scan, and from the File menu. About is there too.
- The lights cannot be switched on while another scan is being added, so that the question how the two fit is not lost.

## 0.5.9 (1 January 2027)

- SpaceMouse: the cap moves and turns the 3D view while the window is in front, as in SolidCraft. It is noticed by
  itself when you connect it; the driver of 3Dconnexion is not needed. Preferences has a page for it: speed, the way and
  the speed of each axis, a level horizon, what each button does, and setting it right when the view creeps.
- For agents and the coming project tree: the scans of an EXStar group can be opened each by itself with its place,
  and several scans saved as one EXStar group. Nothing of it shows in the window yet.

## 0.5.8 (1 January 2027)

- An assistant in the window: write to Claude Code or another agent on this computer, under your own sign-in, and
  it works the program while you hold the scanner. It asks you in its panel before the lights go on and before
  anything is replaced, unless you choose "Do everything". Stop ends at once what it is doing. Claude Code can use
  nothing but this program; other agents keep their own tools, and the panel says so.
- The assistant also works with an API key of your own from Anthropic, without any other program. Windows keeps the key
  in its Credential Manager; it is never shown again, can be removed, and is sent to Anthropic only.
- Its panel opens with the button at the top right. In Preferences > Assistant: which agent starts, what may be done
  without asking for each of them, what is always allowed, the key, and instructions of your own.
- The mesh can be edited: choose parts of it by painting, drawing around them, or pressing a flat place or a loose
  piece, then delete them. Every edit can be undone and done again, also after closing and opening the scan. The
  scan itself never changes. Making the mesh again asks first, as the edits go with the old one.
- Find problems marks every hole, bad spot and loose bit of the mesh. Press a mark to repair it, or repair all in
  one step. Holes that are more than 100 mm around stay open unless you press them, as the scan may end there.
  A long repair shows how far it is and can be cancelled; the mesh is then as it was before.
- Erase and fill takes away a bump, a sticker or a scar you chose, and the surface around it goes on there. New
  surface can follow the curve or the slope around it, or go straight across. A bridge splits a long hole in two.
- Small pieces chooses all loose pieces under a size, so that you see what goes before you delete it.
- Compare a scan with a model of how the thing should be, from an STL, OBJ, PLY or 3MF file: it is laid on the scan
  by its shape, and the scan shows in colours how far it is off, with the numbers beside it and a page to save as
  PDF. Where it is not sure how the model lies it gives no numbers, but asks. In the browser page and for agents;
  the window follows.

## 0.5.7 (1 January 2027)

- Projects: a project puts several scans together, such as the parts of something big, like the components of an
  assembly. The card Project at the left shows its scans. There you begin another scan, copy in a saved one or one
  of EXStar, open, rename and delete scans. Open Scan lists the projects, too.
- Your scans stay where and as they are. A project gets a copy, which is worked on by itself. The program says what
  that takes on the disk, and it can be stopped.
- Scans and projects can be deleted. They go to the Recycle Bin of Windows and can be brought back from there. The
  program asks first, says what goes and what stays, and leaves alone any folder that holds something else. What is
  too large for the Recycle Bin is not deleted.

## 0.5.6 (1 January 2027)

- The corner of the 3D view shows the axes or a solid with a side to press for each view, arrows to turn it a quarter
  and a Home button. The solid is a cube with Front, Top and the others on its sides, or your own scan in small. A
  right click on it, or the new page Navigation in Preferences, chooses what it shows and in which corner.
- The view can lean and go over the top, by the arrows. Home makes it level again.
- Scrolling away as far as it goes no longer makes the scan slide out of the picture.
- Refine shows how far it is while it matches the tags in the pictures, can be stopped there, and does it faster.
- All of SolidCraft's themes: 27 with Dark and Light, under Preferences, Appearance. One for day and one for night
  that change with Windows, an accent colour of your own for each theme, and how clear the cards are in Onyx. The
  whole window follows, also the calibration page and what is drawn on the model; where a colour would be lost on a
  theme's background it gets lighter or darker.
- One Save button in the bar in place of the row of seven: it opens the kinds of file to choose from.

## 0.5.5 (1 January 2027)

- Gaps and places that need another pass are looked for only when you press Find Gaps. Before, every pause and every
  opened scan put marks on the model and a line over it. They go away with the next press, when scanning goes on, and
  when another scan is opened.
- "This area is done" is no longer told, neither with a sound nor with the blue light. Blue means that the scan waits.
- For agents: `scan.check` shows the advice to the person or puts it away, and `checking` in the state says whether it
  is shown. `scan.advice` still looks when asked, without showing anything in the window.

## 0.5.4 (1 January 2027)

- Scanning over shiny paper with numbered tags keeps its place where the paper itself cannot be measured: the
  tags in the picture are enough. Refine uses them too, so a scan that slid there can be put right with Refine.
- Someone who moves behind the object is left out of the model also by Refine, when a scan is opened again or
  frames are taken back, and by Mesh with another detail. Until now only scanning itself left them out.
- Someone who stood behind the object at first and then went away no longer stays in the model.
- A new scan no longer starts out distrustful because of how the last one ended.
- A new scan begins with 0.5 mm detail, the finest the window offers. Before it was 1 mm. What is chosen in Preferences
  still counts.
- Opening a scan no longer writes its file again when nothing changed. From this version on, what a newer version
  wrote into that file stays there.
- Prepared for the assistant (a chat with Claude Code or another agent, or with an API key of your own): the
  program's side of it is in. Its panel in the window comes with a later version; until then nothing of it shows.

## 0.5.3 (1 January 2027)

- A scan opened while other programs fill the graphics card has less detail only until it is opened again. Before, it
  stayed that way until Refine. The program says with what detail it opened, and why.
- A model that grows leaves room on the graphics card for other programs. Before, it did not see what those had taken,
  and could fill the card. With little room left it goes on with less detail, and says so.
- What is cut away or hidden while a long job runs is kept, also when the program is closed before the job ends.
- Meshes finer than 0.5 mm have fewer loose crumbs; no triangles lie back to back.
- After a pause there is no praise any more for a scan that saw things from one place only: "It was seen from one
  place only so far: move the scanner around it".
- "Too near" is told from 21 cm, no longer from 23 cm. In the saved scans that distance did no harm.
- For tests and for working on saved scans without the window: `EINSTAR_CARD_MB` limits how much memory of the
  graphics card a program may take; at the limit the model gets coarser and says so. The window is not limited.

## 0.5.2 (1 January 2027)

- Put the scanner down while scanning and the scan waits by itself after four seconds, with less light. Pick it
  up and it goes on. After five minutes the lights go off. A small object on a turntable that stood still is not
  noticed when it turns again: pause and press Scan.
- Short, quiet sounds tell without looking at the screen: lost, found again, too near, too far, and "this area is
  done". They start on; Preferences switches them off. The light on the scanner goes along:
  green joining, red lost, red and green by turns too near or too far, blue an area is done or the scan waits.
- After a pause the model shows where it is thin or has holes, with one line on what to do, such as "The side facing
  the scanner was seen only from far away: go over it from 30 to 45 cm". For something on a table it also says when
  a whole side was never seen.
- The automatic exposure chooses what gives depth on most of the picture. In dark views that
  should find 45 to 50 % more depth than before (estimated from pictures of one such view); in ordinary ones it
  is about the same.
- For agents: `scan.advice`, `scan.sounds`, and `resting`, `hint` and `thin` in the state. Waiting for frames ends after some
  seconds when the scanner lies still, and says so.

## 0.5.1 (1 January 2027)

- Every picture taken while scanning with colour is kept. Before, often a quarter of the frames or more lost theirs, and
  with it the tags and stickers that hold the scan in place.
- Preferences: what you set is kept for the next start. Look (themes, also light ones, size of the contents, 3D view),
  scanning, stickers and tags, mesh, light and calibration, mouse and keys, files. Ctrl+, or the gear at the top.
- The program can open the last scan again when it starts, and Ctrl+S saves the kind of file you choose.
- The grid lies under a model without a table, such as one made of two scans, and no longer cuts through it.

## 0.5.0 (1 January 2027)

- Scan an object, turn it over, scan it again, and make one scan of both: Add Scan. It fits the two by numbered
  tags or stickers on the object, or by its shape; where it is not sure it asks which way is right, or for three
  places pressed on both. The result is a new scan without the table; the two originals stay.
- Mesh takes out the roughness of the scan, by 0.1 mm at most. It can be turned off, or made stronger.
- It can also make do with fewer triangles, by number or by how far the shape may differ, and "closed" gives a
  watertight mesh for printing, without small loose pieces.
- In a narrow window the buttons keep their whole names; what does not fit is in the menu under the group.
- Closing the card for adding a scan in any way stops the search for how they fit, also with its button or Calibrate.
- An EXStar project whose opening had finished is kept in the list when the program is closed just then.
- Asking an agent for a command by words is no longer misled by the names of settings.
- Saving over an older OBJ loses nothing when one of its files cannot be replaced, as when its picture is open in
  another program: the older ones stay as they were. Materials and pictures of another OBJ are not replaced.
- Saving with photos can be cancelled until the files are written.

## 0.4.3 (1 January 2027)

- Adding another scan: a place counts only on the scan that is on the screen, a mark shows at once, and the
  ways can be confirmed only when the one chosen is drawn. Leaving also stops the search for how they fit.

## 0.4.2 (1 January 2027)

- 3MF files leave out triangles that lie back to back where holes were filled, and saving as ASC no longer
  reports triangles.
- Ready for adding another scan of the same object to this one, such as of its other side: a button "Add Scan",
  a choice where it fits in more than one way, and numbered places to press on both where it cannot tell.
  It shows once the program can do it.
- Mesh tells how far off most of the surface is from what was measured, next to half of it.

## 0.4.1 (1 January 2027)

- GLB and OBJ with photos can be saved of a mesh, also one with another detail than the scan's. They were refused
  as soon as there was a mesh, and the window did not offer STL and 3MF for it.
- 3MF files of a mesh with all holes closed are closed. Where surfaces touch they still had open edges.

## 0.4.0 (1 January 2027)

- A scan shows as points. When it is done, Mesh makes the surface from it, at the scan's own detail or
  another, with holes left open, small ones closed or all of them. It is kept with the scan, and as long as
  the scan has not changed since, it is what the files hold.
- "Close all holes" now closes them all. Where surfaces touched, whole holes stayed open and were not counted
  by the check either, so that a file for printing could have a side missing without a word.
- For agents: a scan can pause by itself at a number of frames, a cut can keep what is inside the outline, and
  the check tells how well a place was seen while the mesh is shown, too.
- Saves models as GLB with the scan's photos on the surface, as OBJ with a picture, and as 3MF for printing.
  On the command line: `--export SCAN --out FILE [--photos]`.
- Saving a scan through a link that leads into EXStar's own folder is refused.
- In a small window nothing overlaps any more: the message at the top and the scan's name make room.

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
