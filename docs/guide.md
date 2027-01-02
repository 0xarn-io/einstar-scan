# Guide

From plugging in the scanner to a file for a 3D printer or for CAD. Words in **bold** are the names that you see in the
window. Agents have [a page of their own](agents.md), and so has
[a phone or tracker on the scanner](addon.md).

- [The driver, once](#the-driver-once)
- [The window](#the-window)
- [Scan](#scan): prepare, start, scan, close the gaps
- [From the points to a mesh](#from-the-points-to-a-mesh)
- [Save for a printer or for CAD](#save-for-a-printer-or-for-cad)
- [Check and measure](#check-and-measure)
- [Several scans together](#several-scans-together)
- [The assistant](#the-assistant)
- [Mouse and keys](#mouse-and-keys)
- [When something does not work](#when-something-does-not-work)
- [Your files](#your-files), [what it does to the scanner](#what-it-does-to-the-scanner), [command line](#command-line),
  [tests](#tests)

## Try it without a scanner

Each release has a second zip, whose name ends in `try-without-a-scanner`. It is the same program with a recording of a
made-up part: a bracket on a table. You need the graphics card, but no scanner and no driver.

1. Unzip it into a folder of its own and open `Try Without a Scanner.cmd`.
2. Press **New scan**, then **Scan** at the top. The bracket grows for about 25 seconds, until **The recording has ended**
   shows. Start alone only plays the recording; what is in the scan is what comes after you press Scan.
3. Press **Finish**, then **Do it** in the panel that opens. The table goes, and the mesh is made.
4. Choose **Inspection** with the large button at the left, then **Compare** > **Choose Model**, and take `bracket.stl` from
   the folder `example`. That is the bracket as it was drawn. The scanned one has three mistakes, on purpose: can you find them?

For another go press **New Scan** in Scanning. What you scan here is kept in `example\scans`, apart from real scans. If you have an
Einstar later, `Start Einstar Scan.cmd` in the same folder uses it.

## The driver, once

Windows has to use its general USB driver, WinUSB, for the scanner. [Zadig](https://zadig.akeo.ie) sets
that up:

1. Close EXStar, plug the scanner in and start Zadig.
2. Options > List All Devices, then choose `SHINING-CAM` (USB ID `3267 0003`). Make sure it is this one:
   another device would stop working.
3. Choose `WinUSB` on the right and press Replace Driver.

EXStar brings a driver of its own, so expect it not to find the scanner while WinUSB is chosen. To go back:
Device Manager, the scanner, Update driver, Browse my computer, Let me pick from a list, and choose
Shining3D's driver.

## The window

Plug the scanner in and open `Start Einstar Scan.cmd`. The start page offers **New scan**, **Open a saved scan**, and your
last scans with a picture of each. If it says **Connect the scanner** instead of New scan, wait a few seconds and press
that: the program starts once more and looks for it.

The large button at the left of the toolbar, **Workspace**, switches between the three parts of the work, each with tabs
of its own:

| Workspace | For | Tabs |
|---|---|---|
| **Scanning** | the scanner, and the points as they come in | Scan, Setup, View |
| **Processing** | from the points to a finished mesh | Points, Mesh, DFM, View |
| **Inspection** | measuring and comparing, which changes nothing in the scan | Measure, Features, Compare, View |

Processing and Inspection switch the scanner's lights off.

The cards at the sides are panels. Drag one by its header to dock it left or right, let it float, or drop it on
another to have both as tabs. **View** > **Panels** brings back one that you closed, and **Reset Layout** puts all where
they were.

A button that is grey says why when you point at it. Where the window is too narrow for all buttons of a group, press the name
of the group below them, such as **Clean Up**: the menu there has all of them.

Looking for something? Press Ctrl+K, or the field in the title bar, and type a few words, such as "smooth", "hole" or "stl".
Each line says where the button is and which key it has. Choose with the arrows and press Enter: the tab opens and the button is
pressed. Commands that have no button are found there, too.

Messages come up at the bottom right. A red dot means that something did not work, a yellow one that it is worth a look, and a
plain one is news.

**File** > **What is new…** tells what each version brought, and marks what came since you last looked.

Closing the window ends the program. When something would stop with it, such as work that still runs or an agent, it asks first,
and Enter ends it. Only when a scan is not saved yet or a calibration runs does Enter stand for **Keep Running**.

## Scan

### Prepare

Press **New scan** on the start page. Nothing lights up yet.

- Put the object on a table with some pattern, or with a few things around it. The program finds its place by shape, so a
  bare table with one round thing on it gives it nothing to hold on to.
- Round, flat or very even objects need markers: round stickers, or numbered tags. **Setup** > **Tag Sheet** makes a sheet
  of tags to print at 100 %; [here is one ready](tags-20mm.pdf). Tick the kinds that you use under **Setup** >
  **Stickers and Tags**: only those are looked for. Two or more should always be in view, each number may be there only
  once, and nobody may move them during the scan. Leave **Colour light** on where it has to be exact. They are found without
  it as well, but fewer of them and less exactly.
- Shiny, clear and black surfaces scan badly. Make them dull where you can.
- In the panel **Scan settings** choose the detail before you begin: 0.5 mm for things up to the size of a shoe box, 1 mm
  for a chair, 2 mm for larger ones. Fine detail on a large object fills the memory of the graphics card.

### Scan

1. Press **Start**. The lights go on: do not look into the scanner.
2. Hold it 30 to 50 cm from the object and press **Scan**. The Space key and the middle button of the scanner do the same.
3. Move slowly, about a hand's width a second, and keep some of what is already scanned in view.
4. Press **Pause**. You can go on with **Continue** whenever you like, also on another day.

You do not have to look at the screen. The program tells you how it goes:

| What happens | Sound | Light on the scanner | Do this |
|---|---|---|---|
| All is well | | green | go on |
| It is lost | two falling tones | red | go back to a part you already scanned and hold still |
| Found again | two rising tones | green | go on |
| Too near | three high tones | red and green in turn | move back a little |
| Too far | two low tones | red and green in turn | move closer |
| A side seen too flat to measure | two high tones and a lower one | green | go lower, or round to that side, as the line on the screen says |
| The lights are on, but it does not scan | | blue | press Scan |

Put the scanner down and the scan waits until you pick it up. After five minutes of lying still the lights go off.

The middle button of the scanner scans and pauses; held, it switches everything off. The two others make the pictures
darker or brighter.

If the last moments went wrong, pause and press **Take Back**: it forgets about three seconds each time. It needs a scan
that is a little longer than that.

### Close the gaps

Pause and press **Find Gaps**. The program marks what it has not seen well and says where it is, the largest first. Press
Continue, point the scanner straight into each gap, and look again. Then press **Stop**, which switches the lights off.

### The other side

To get the underside as well, turn the object over and make a second scan. Then open the first one, choose
**Processing** > **Points** > **Add Scan**, and pick the second. The program finds how they fit by their shape and by tags,
and asks when it is not sure: say that it is right, or press the same places on both. The result is a new scan; the two
stay as they are.

## From the points to a mesh

Choose **Processing**. The short way is **Finish**: it shows a list (refine, hide the table, delete small pieces, make the mesh,
check it, and save a file if you tick that), does one after the other, and can be stopped. Before refining it keeps the scan as
a copy. At the end it says what was done and how good the scan is.

Or do it step by step. Under **Points**:

1. **Refine** finds better places for all frames together and builds the model again. Do this first.
2. **Hide Table** leaves out the table and all below it. A table is only what something stands on: with none in the scan, the
   button says so, and you cut instead.
3. **Cut** takes away what you do not want: draw a lasso, rectangle, circle or polygon around it. These cut through the whole
   depth, so turn the view before you press **Cut** or Enter, by dragging with the right button. Esc drops the outline,
   and **Keep Inside** cuts away all around it instead. For scraps
   close to the object take the **Brush**: paint over them and press Enter. It takes only what is near the surface you paint
   on, nothing behind it; `[` and `]` change its width. **Only What Is
   Seen** does the same for an outline: the surface in front goes, and what lies behind it stays. **Undo Cut** takes the last cut back.
4. **Keep Box** is for a scan with much of the room round the object. What is red goes. The first
   box is rather too large, and with **Hide Table** pressed before, it lies close to the object. Drag the round handles on its
   sides, or turn it by **Turned**, and press **Cut outside**. **Cut Below** does the same with a height alone. You can use
   another tool in between: press the button again, and the box is as you left it. **Undo Cut** brings back what was cut.
5. **Small Pieces** marks loose bits, and **Delete** in its panel removes them. **Noise** does the same for single points that
   stick out of the surface around them and were seen little; edges of the object stay. Press it after Refine, which moves the
   points. **Undo Cut** brings back what either of them deleted.

Under **Points** you also say how the scan stands, in the group **Position**. Do it before you save for CAD, where a scan that
lies askew is hard to work with:

- **Centre** brings the middle of what is left after cuts over the zero point and stands it at height 0.
- **Axes** opens the card for which way is up and which is the front. Choose **Face** and what it becomes, such as the
  bottom, and press that flat face on the scan. Or choose **Cylinder** and press a hole or a shaft, or **Edge** and press its
  two ends: it then lies along X, Y or Z. Begin with the bottom. For the next one, press **Press it** first.
  **Press a place** in the same card makes the place you press the zero point.
- **Square It** turns the scan about Z until its sides lie along X and Y.
- **Move and Turn** shows a handle in the middle of the scan. Drag an arrow to move the scan along X, Y or Z, and a ring to
  turn it about that axis. The numbers in the card follow; or type them, see the scan stand there, and press **Apply**. Hold
  Ctrl while you drag for whole millimetres and steps of 15°. Esc puts the scan back where it was.
- **Reset Position** puts the scan back to how the program stood it.

Measures, cuts, the mesh, a comparison and the files you save all follow. Each step can be taken back in the card, also after
you open the scan again. Only a project for EXStar is saved as it was scanned.

Under **Mesh**, choose the type of mesh and press **Make Mesh**:

| Type | Holes | Good for |
|---|---|---|
| **Open** | stay as they were scanned | seeing exactly what was scanned |
| **Open, cleaned** | small ones are filled, loose bits are gone, ragged edges are tidied | going on in CAD, parts that are open by nature |
| **Watertight** | every one is filled; one closed surface | a closed model. For a 3D printer go on to [DFM](#ready-to-print) |

What is filled is a guess, not a scan. Where it matters, scan that place again. Watertight goes smoothly across
what is missing when the object was scanned from all sides. Where one side was hardly scanned, or the object is very large, it puts
flat covers on the holes instead, and a message says so.

**Make Again** makes the mesh anew from the points, such as after another cut. What you changed on the old mesh goes with it.

The tools beside Make Mesh work on the mesh that is there. Press one, and the card at the left becomes the card of that tool: what
to do, its settings, and a button that does it, mostly **Apply**. The card then says what was done, and **Undo** in it takes it
back. Esc, or a press on the tab **Mesh**, brings back the settings for Make Mesh.

| Group | Tools |
|---|---|
| **Clean Up** | **Remove Loose Bits** takes away the small bits that float beside the object. **Pieces** lists what does not hang together |
| **Choose** | **Paint**, **Draw Around**, **Area** and **Loose Piece** choose a part of the mesh. Hold Ctrl to take away from what is chosen |
| **Chosen Part** | **Delete** leaves a hole. **Erase and Fill** lets the surface around go on there, for a bump or a sticker |
| **Repair** | **Repair All** mends bad spots, tiny holes and small loose bits. **Find Problems** marks them, and a press on a mark repairs it. **Bridge** lays a strip across a long hole |
| **Surface** | **Smooth**, **Flatten**, **Remove Spikes**, **Sharpen Edge**, and **Fewer**, **More** or **Even Triangles** |
| **Shape** | **Thicken** gives an open surface a wall, **Hollow** leaves only a wall of a closed mesh. **Push** moves the surface out or in, **Scale** changes the size, and **Turn Over** turns an inside-out surface round |

- Tools that are not in sight are in the menu under the name of their group.
- The card says whether a tool works on the chosen part or on the whole mesh. Flatten and Sharpen Edge need a chosen part.
- Paint takes what you see, and Draw Around all that is inside the outline, also behind. **Right through** in the card changes that.
- Smooth, Flatten and Push can also be painted on: tick **Paint it on**.
- To cut away what stood around the object, use **Keep Box**, **Cut** or **Small Pieces** under **Points** before you make the mesh.
- **Undo** and **Redo** go through all steps.

Did you scan several things at once? Press one in the list of **Pieces**, or on the model. **Save Chosen…** makes a file of it, and
**Keep Only This** takes away the rest.

## Ready to print

The tab **DFM** in Processing (design for manufacturing) gets the mesh ready for a 3D printer. It needs a mesh, of any type.

![The tab DFM: the bracket was made printable, and the card says what was found](pictures/dfm.png)

1. Choose under **Printed with** how it will be printed: filament, resin or powder. Each brings its usual numbers for the thinnest
   wall and the narrowest gap, and for resin and powder how wide an opening a hollow needs. They are guides: look up what your
   printer and material can do, and change them. Then it says **My own numbers**. What you chose is there again the next time.
2. Press **Make Printable**. It makes one closed body of the mesh, in which nothing runs through itself. The new surface lies on
   the scanned one and goes smoothly across what was not scanned. **Lower side** says what becomes of it below: flat where it stood
   on the table, always flat, or round.
3. Read **What a print needs** in the card: closed, one piece, walls thick enough, something flat to stand on. Places that are
   too thin are marked on the mesh. **What was made** says how much of it is filled in, not scanned.
4. Press **Show Walls** to see how thick it is everywhere: from dark red to orange where it is thinner than the thinnest wall, then
   yellow, and grey where it is thick enough. A second press brings the colours of before back. It needs a closed mesh, so it is
   grey until Make Printable or Check has found one.
5. Press **Save 3MF**, which keeps the colours of the scan, or **Save STL**. When the mesh is not ready, you are asked first.

**Cut Flat** cuts the mesh along a plane and closes it there with a flat face, such as to give it something to stand on. Say
which way the cut goes and which side stays, and drag the round handle on the model or type the height. What is hidden is what
goes. Then press **Cut here**, and **Check** once more, because the mesh is another one now.

What was not scanned is a guess, here as well. Look at holes that go through the object, above all from below: where the
scanner saw too little in them, one can come out closed with a thin skin. Show Walls makes such a skin easy to see, and when it lies
at the bottom, Cut Flat just above it opens the hole again. **Undo** takes back Make Printable and Cut Flat. **Check** alone looks
at the mesh as it is and changes nothing.

## Save for a printer or for CAD

Press the word **Save** in the toolbar and choose under **Save mesh as**, **Save points as** or **Send to**. The picture above the
word saves at once, as Ctrl+S does, in the kind that has Ctrl+S beside it in these menus.
**Preferences** > **Files** says which kind that is, and **File** has the same menus.

| For | Choose |
|---|---|
| 3D printing | **3MF** (with colours) or **STL**, best from the tab [DFM](#ready-to-print) |
| CAD | **STL** or **OBJ**. Or **Send to** > **SolidCraft**, if you have it, which saves the mesh (the points, if there is no mesh) and opens it there |
| Pictures and the web | **GLB with photos** |
| Blender and the like | **GLB with photos** or **OBJ with photos** |
| Other programs for scans | **PLY**, or the points alone as PLY or ASC |
| EXStar | **Send to** > **EXStar, as a project**. The scanner must have been connected when the program started, and cuts are not taken along |

**Pack for an Agent** makes a folder in `exports`, and the same as a ZIP, for an AI agent that does not have this program: the
mesh with fewer triangles, the shapes and dimensions you measured, cross-sections, views from all sides, up to 16 of the colour
photos, and a text that explains them. If you measured no shapes, it finds the flat faces, holes and round posts by itself. Choose the one for CAD and the text also says how to build the part again as a CAD model.
It first asks what the part is for and which sizes have to fit something else. The agent reads that before all else, so a line such
as "holds a 22 mm tube, the four holes take M6 screws" helps it. You can leave it empty.
The photos are cropped to the object, but what stood right behind it can still show: look at them before you pass the folder on,
or leave them out.

Files are in millimetres, except GLB, which is always in metres. In CAD the scan is a mesh, not a solid with faces: use it
to draw over and to measure from.

## Check and measure

**Inspection** has these tools. None of them changes the scan.

- **Measure**: the distance between two points, or a cut across the model at the height you choose, which **Save DXF**
  saves as a drawing for CAD.
- **Report Card**, beside Measure: what was covered and where gaps are, how fine the scan is, whether all frames are
  joined, whether the mesh is closed and how much of it is filled in, and the size. A dash stands for a plain fact. A press on a line goes to what helps.
- **Features**: **Find All** looks for the flat faces, holes and round posts by itself, and leaves out what it is not sure of.
  Large faces that are bent a little count as well, and each says how flat it is, such as "flat to 0.88 mm".
  Or choose **Plane**, **Cylinder**, **Sphere** or **Cone**, then press that place on the model, such as a
  cylinder for a hole or a shaft. The shape is fitted to all of that surface and comes into the list. Choose one or two in
  the list to add a dimension, with the size it should have and a tolerance. It says whether it is within the tolerance,
  out of it, or too close to the limit for this scanner to tell. **Save CSV** makes a table of them, and **Save PDF** pages
  to print.
- **Datums**, for a part with a drawing: choose a shape in the list of Features and press **Make Datum A**, then the next ones for
  B and C. **Line Up Scan** turns and moves the scan so that they lie on X, Y and Z, with the zero point where they meet. A is met
  exactly, B and C as far as the ones before leave it open. Beside each you can choose which side or axis it becomes.
  **Undo Line Up** takes it back. A hole through a thin plate is often too short to tell its direction by itself, so choose the
  face it stands on before it.
- **Compare**: choose a file of how the thing should be. STL, OBJ, PLY and 3MF always work; STEP files and SolidCraft's designs
  need SolidCraft on this computer. Cut away what does not belong to the object first. The colours show how far
  off each place is, the worst places are listed, and **Save Report** makes a PDF with the same list, and
  with the features and dimensions measured on the scan. The file may also be of something much larger, of which you scanned one
  detail. When all your datums are on the design, which has to be a STEP file or a SolidCraft design, Features shows **Lay Design
  on Datums**: it lays the design on them instead of fitting all of it.

A handheld scanner like this is good to about 0.1 mm at best, so this is no certified measurement.

## Several scans together

A project holds several scans, like the parts of an assembly. Make one in the panel **Project**: **New Project**, or, while
a scan is open, **New Project with a Copy of It**. **New Scan** there makes a
scan that lies in the project, and **Bring In…** copies one of your others into it. Deleting a project puts the scans that are in
it into the Recycle Bin.

**Put in Place** lays a scan where it belongs beside those that are in place already, by numbered tags, by plain
stickers or by surfaces that both show. The menu of a scan (right click) lets you choose one of these ways. So each scan has to show
a bit of its neighbour, or the same markers. Nothing in the scans changes: they are only shown together, and the eye in the list
hides one.

Was the object moved among its tags or stickers between two scans? Then it asks which way to take, and shows each: the object
lies on itself, which is right for one object, or the tags lie on each other, which is right for the parts of something bigger.

When two or more are in place, **Fit All Together** lays all of them on each other at once. So small errors do not add up from
one scan to the next, and a ring of scans round something big closes. It says how well they fit and which one fits worst.
**Undo Places** takes the last of these steps back.

**Make One Scan** makes one new scan of all that are in place, and **Make Mesh** then one mesh of it. What was cut away in them
stays away, and the scans themselves stay as they are.

Meshes, measures and files are still of the one scan that is open. To make one model of them, use Make One Scan, or Add Scan for
one that is in no project.

**File** > **Save project as…** puts a whole project into one file (`.escan`): all frames, cuts, meshes and edits, and where
each scan lies. For a scan that is in no project it is called **Save scan as a file…**. Open the file with **File** > **Open** >
**Project file…**, drop it on the window, or double-click it. It is unpacked into `scans`, and work goes on there; the file stays
as it is until you save again.

- Such a file is about as large as the scans in it. It is an ordinary ZIP, and [the page on the format](format.md) says
  what is in it.
- With colour on, it holds the photos taken while scanning, with whatever stood around the object. Think of that before you
  pass one on.
- The window tells Windows to open such files with this program, for your user account only. **Preferences** > **Files**
  switches that off. Do so before you delete the program.

What is open has a tab at the top of the window. Closing a tab deletes nothing.

## The assistant

The assistant is an AI agent that works the program for you while you hold the scanner. Ctrl+Shift+A opens its
column at the edge of the window. Choose which one: an agent on this computer, such as Claude Code, under your own sign-in, or Claude with an
API key of your own. An agent needs a small program installed first; [the page about agents](agents.md) has the one line for
it. Then write what you want, such as "make a closed mesh and save it for printing".

With nothing said yet, the panel suggests what to begin with, such as what is wrong with this scan. An answer can name a place as
a link, and a press on it turns the view there. What it cut away or changed on the mesh has an **Undo** beside that step, and what it
saved a **Show**, which opens the folder.

How much it may do alone in this program is up to you. It begins with **Make edits**: you are asked before the lights go on,
before a file is written and before anything is replaced. With **Ask first** you are asked before every change, and with
**Do everything** only before scans or projects are deleted or others on the network may send places. Some agents also have
tools of their own, which this does not hold back; the panel says so. What you write goes to the maker of that agent,
together with what the agent reads here, such as numbers and pictures of the scan. [More about agents](agents.md).

## Mouse and keys

| Do this | For |
|---|---|
| Drag with the left or right button | Turn the view |
| Drag with the middle button, or with Shift | Move it |
| Wheel | Zoom to where the pointer is |
| Double click, or Home | Back to the first view |
| End | Show everything from where you look now |
| Space | Scan or pause |
| Ctrl+Z, Ctrl+Y | Undo, redo. A cut cannot be redone |
| Ctrl+O, Ctrl+S | Open a scan, save the model |
| Ctrl+K | Find a button or a command by a few words |
| Ctrl+Shift+S | Save the project, or the scan, as one file |
| Ctrl+Shift+A | The assistant |
| Esc | Put the tool away |

These are the most useful ones. **Preferences** > **Mouse and keys** shows all of them, by where they work.

A SpaceMouse works, too. **Preferences** has pages for it, for the themes, for what new scans begin with, for
[a phone or tracker on the scanner](addon.md) and for more.

## When something does not work

- **The scanner is not found.** Is the driver WinUSB ([above](#the-driver-once))? Is EXStar closed? Plug the scanner in, wait
  a few seconds and press **Connect**. If it was unplugged meanwhile, close the program and open it again.
- **"Scanning is not possible on this computer"**, or no 3D view: the program needs a separate graphics card with Vulkan.
  Graphics built into the processor are not enough.
- **It gets lost again and again.** Move slower and keep more of the scanned part in view. Put things or tags
  around the object.
- **The model became coarser.** The graphics card ran out of memory. Close other programs that use it, or choose a
  coarser detail from the start.
- **The disk is full.** Scanning pauses and the window says so. Nothing is lost: make space and leave the program open. What was
  refused is written by itself within seconds, and you go on in the same place. Until then no project file or copy can be made of
  that scan. Beside the message, **Free Up Space** opens the page of Windows that shows what fills the disk, and **Save Model**
  saves the model somewhere else.
- **It is something else.** [Tell us](../../../issues) which version you have and what you did. `program.log` in the folder
  of your scans says when the program started and ended; look through a file before you post it.

## Your files

Every scan is saved while you make it, in a folder of its own in `scans`, named by date and time. Scans of a project lie in
the folder of that project. In the folder of a scan:

- `frames.bin` holds all depth pictures. Scanning only adds to it. Taking frames back leaves them out of the
  model from then on.
- `scan.json` holds what was decided afterwards: better places, cuts, holes, frames taken back.
- `mesh.bin` is the mesh last made of it, and `edits.bin` what you did to it. A mesh can be made again at any time; a copy of a
  scan starts without.
- `inspection.json` holds the features and dimensions, and `title.json` the name you gave the scan.
- `picture.png` is the small picture on the start page, and `look.bin` what is shown of the scan beside others in a project.
  Both come back by themselves when they are gone.

Beside the scans are the calibrations made here (`calibration-....json`), and what you chose: `settings.json` for the
window, `markers.json` for the stickers and tags, `sounds.json`, and `assistant.json` for the assistant. Conversations are not
kept by this program, and an API key is not in a file but in the Windows Credential Manager. `program.log` says when the
program started and ended. Models saved without a file name, and those opened in SolidCraft, go into `exports` beside `scans`.

Scans are deleted only when you remove one from a project or delete the project (or let an agent do it). The program asks
first and puts them into the Recycle Bin. A scan that is in no project is deleted in Windows, with its folder.

When the window starts, it tells Windows to open `.escan` files with this program, for your user account only, and says so
once. To take that back, switch it off in Preferences > Files. Do so, or run `einstar-probe --file-type off`, before you
delete the program. After you moved the program, start it once at its new place: the copy that was started last opens the files.
From a temporary folder, such as the view into a ZIP, or a build folder (`target/release`) nothing is told to Windows, unless
`shortcut.ps1` made the shortcut to what is built there.

## What it does to the scanner

- It only changes settings that are gone when the scanner is unplugged: lights, exposure, cameras on
  and off.
- It reads the scanner's calibration and never writes to it. Nor does it write the scanner's memory or
  firmware, or restart it. A calibration made here stays on the computer, and you can always go back to the
  scanner's own.
- The lights go on only when you start, scan or calibrate, or an agent does it for you, and stay on only while the
  window or page can be seen (not minimised) or an agent is at work. They go off on Stop, in Processing and Inspection, when the scanner has
  lain still for five minutes, when the program ends, and when pictures stop coming. If the program cannot confirm
  that they are off, it says so and keeps trying while it runs. Unplugging the scanner always turns them off.
- `--capture` takes a few pictures without a window, and turns the lights off again by itself.

## Command line

Start `einstar-probe.exe` in the folder where your scans should go, or say where with `--scans`:

| Command | Does |
|---|---|
| `einstar-probe --app` | Opens the window, as `Start Einstar Scan.cmd` does |
| `einstar-probe FILE.escan` | Opens a project that was saved as one file, in the window that is open already if there is one |
| `einstar-probe --file-type off` | Windows no longer opens such files with this program; `on` brings it back |
| `einstar-probe --live` | Opens a page in the browser instead, at http://127.0.0.1:8317. It scans, makes and repairs meshes, compares and saves, but has no projects and no features |
| `einstar-probe --live --replay FOLDER` | Scans from a recording of another camera that makes depth, as if it were connected. What has to be in the folder stands at the top of [stream.rs](../crates/einstar-probe/src/stream.rs) |
| `einstar-probe --missing-depth FOLDER --out NEW` | Shows where infrared pictures give no depth, and why. See below |
| `einstar-probe --call state.read` | Runs one command in the program that is already running, and prints the answer |
| `einstar-probe --mcp` | Lets an AI agent use the program that is already running |
| `einstar-probe --commands` | Lists all commands with their parameters |
| `einstar-probe` | Lists the scanner and the driver it uses |

The page is also there while the window is open. It can be reached from this computer only. A wrong
option prints all there are; they are explained at the top of
[main.rs](../crates/einstar-probe/src/main.rs).

### When a scan has no depth somewhere

Set `EINSTAR_KEEP_INFRARED` to a folder before the program starts. From then on every scan also keeps its two infrared
pictures of each frame there, in a folder that is called like the scan. They take about 1.2 to 1.7 MB for each frame, which is
about 1 GB for a minute of scanning, and are not deleted with the scan. Without it nothing is kept.

`einstar-probe --missing-depth FOLDER --out NEW --of-scan SCAN` then draws some of them into the folder `NEW`, with the
pixels without depth in the colour of what is behind it: hidden from one camera, seen too steeply, too dark and so on. Give
one picture instead of the folder to look at that one. It also prints the shares; `--of-scan` adds how steeply the surface
was seen, as the other frames of the scan know it, and can be left out.

`EINSTAR_DEPTH_LEAN=1` finds more depth on sides that are looked down on steeply. It is being tried, and off otherwise.

## Tests

`cargo test --release` runs them all. They need a graphics card, but no scanner. They take about 3 GB of its memory at most.
`EINSTAR_CARD_MB` sets that limit, also for `--track`, `--refine` and the viewer; at it the model gets coarser.

With `EINSTAR_FOLLOW_GAPS=1`, refining also follows lost frames over ground that is not in the model yet. This is being
tried out and off otherwise.

`tools/checks.ps1` runs those that need no graphics card.
