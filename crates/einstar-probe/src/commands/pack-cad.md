## How to build it again in CAD

The command names are those of SolidCraft. In another CAD program do the same by its own means.

Do not turn the mesh into a solid: the result is thousands of small faces that nobody can edit. Build the part from
sketches and features, and use the mesh to take sizes from and to check with.

1. Look at the views and photos and read `features.json`. Say in a few words what the part is, what it is made of (plate, boss,
   holes, ribs) and in which order you will build it. Parts are usually symmetric and have round sizes: 59.93 is most
   likely 60. Use the round number where it is within the uncertainty, and keep a list of what you rounded.
2. Write down the checks before you build: the size along its own sides (`own.faces`, and `own.box` where a side is open), each
   hole's diameter and place, each thickness.
3. Put the scan in: `file.insert_mesh {"path": "<this folder>/{mesh}"}`. Leave `origin` and `units` alone, or it no
   longer fits the numbers. The body is called `scan`. It is only to look at while you build.
4. Build the largest body first, from sketches with dimensions. A plain shape, such as a box with round corners, is fastest
   drawn from the numbers. Only for a free outline make a sketch on the plane of a section and let
   `sketch.fit_curves_to_section {"body": "<the mesh body>"}` draw lines and arcs through the scan there: expect many short
   pieces that have to be joined and given dimensions. `mesh.section_stack` with a `plane` and a `spacing` shows many heights at
   once, to see where the outline changes. Then extrude it, or revolve it if the part is round. Draw the part square to x and y,
   in the numbers of `own`: those are counted from the same 0. At the end turn the finished body by `own.turned_deg` round the z
   axis through [0, 0, 0]. Then it lies on the scan, and needs no shift. Real parts can lean by some tenths of a degree besides:
   the `facing` of a `shape` tells.
5. Make holes and bosses from the cylinders in `shapes`: the axis from `at` and `axis`, the size from `diameter_mm`.
   A plane with a `flatness_mm` above 0.5 is bent: decide from the sections whether the part is meant to be flat there.
   A cylinder's `length_mm` is only what was seen of it; where it begins and ends, the planes say.
6. Fillets and chamfers last. A scan makes every sharp edge look like a fillet of 0.3 to 2.5 mm, and fills inner
   corners: do not copy those. Look in the photos whether an edge is crisp. Take a
   thread from its standard by the measured diameter.
7. Check against the scan: `pointcloud.insert {"path": "<this folder>/points.ply"}`, then
   `pointcloud.deviation {"cloud": "<its name>", "body": "<your body>", "tolerance": 0.2}`
   gives the distances of the scan from your part and the worst places. Look at each of the worst places. It is one of:
   something you left out, a wrong size, or the scan being wrong there (see below). Fix the first two and go on.
   Do not check with the mesh itself: it has hardly any corners on flat faces, so the share would be far too small. If
   something else was left in the scan, write a PLY without those points to a place of your own and take that.
   Rounded edges, inner corners and thin pins count against you although the scan is wrong there: give the share without them, too.
   This check says nothing about what was not scanned: a part can fit the scan everywhere and still be wrong there.
8. Report the numbers: the share within the tolerance, the largest distance that is not explained, what you rounded,
   and what you could not know from the scan.

