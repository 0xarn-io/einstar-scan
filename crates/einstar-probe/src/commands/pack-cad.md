## How to build it again in CAD

The command names are those of SolidCraft. In another CAD program do the same by its own means.

Do not turn the mesh into a solid: the result is thousands of small faces that nobody can edit. Build the part from
sketches and features, and use the mesh to take sizes from and to check with.

1. Look at the views and photos and read `features.json`. Say in a few words what the part is, what it is made of (plate, boss,
   holes, ribs) and in which order you will build it. Parts are usually symmetric and have round sizes: 59.93 is most
   likely 60. Use the round number where it is within the uncertainty, and keep a list of what you rounded.
2. Write down the checks before you build: the size in x, y and z, each hole's diameter and place, each thickness.
3. Put the scan in: `file.insert_mesh {"path": "<this folder>/{mesh}"}`. Leave `origin` and `units` alone, or it no
   longer fits the numbers. The body is called `scan`. If more than one thing is in the mesh, or something else touches the part,
   write a mesh with only the triangles of your part to a place of your own first and take that: otherwise step 7 counts
   the rest as errors. (A PLY without faces goes in with `pointcloud.insert`.)
4. Build the largest body first, from sketches with dimensions. A plain shape, such as a box with round
   corners, is fastest drawn from the numbers. Only for a free outline make a sketch on the plane of a section and let
   `sketch.fit_curves_to_section {"body": "<the mesh body>"}` draw lines and arcs through the scan there: expect many short
   pieces that have to be joined and given dimensions. `mesh.section_stack` with a `plane` and a `spacing` shows many heights
   at once, to see where the outline changes. Draw the part square to its own axes and turn it by `turned_deg` as a whole. Then extrude it, or revolve it if the part is round.
5. Make holes and bosses from the cylinders in `shapes`: the axis from `at` and `axis`, the size from `diameter_mm`.
   A cylinder's `length_mm` is only what was seen of it; where it begins and ends, the planes say.
6. Fillets and chamfers last. A scan makes every sharp edge look like a fillet of 0.3 to 1 mm: do not copy those. Take a
   thread from its standard by the measured diameter.
7. Check against the scan: `pointcloud.deviation {"mesh": "<the mesh body>", "body": "<your body>", "tolerance": 0.2}`
   gives the distances of the scan from your part and the worst places. Look at each of the worst places. It is one of:
   something you left out, a wrong size, or the scan being wrong there (see below). Fix the first two and go on.
   It measures at the corners of the triangles, and flat faces have few: divide the mesh evenly first if the share matters.
   This check says nothing about what was not scanned: a part can fit the scan everywhere and still be wrong there.
8. Report the numbers: the share within the tolerance, the largest distance that is not explained, what you rounded,
   and what you could not know from the scan.

