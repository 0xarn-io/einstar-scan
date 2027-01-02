# Judging a scan

Pause and `wait {"for": "ready"}` first; otherwise you judge an old model (`ready: false` in the answers).

## Where to go again: `scan.advice`

It looks only when asked, while the scan is paused, and tells where the surface of the object has gaps that the
scanner hardly ever looked into, the largest first. Openings the object has itself are left out, and so are places
that stayed empty although they were scanned often: those are dark or shiny, and need another angle, more light or
scanning spray, not just another pass. Places seen badly are red in `screenshot {"of": "model", "show": "seen"}`.
Tell the person in your own words where to go and how to hold the scanner, then
`scan.start`. The sides are as seen from where the scanner was last. For something on a table it also says when a
whole side was never seen; otherwise it cannot know of that, so look at the pictures, too.

## Numbers: `model.check`

Compare with what ordinary scans give, not with a perfect one. Three real scans of 700 to 1,180 frames, a
minute or two of scanning each, gave the values under "Usual". They are a yardstick, not a limit: the picture
and a known measure decide.

| Entry | Usual | Otherwise |
|---|---|---|
| `size_mm` | Close to what the person says it measures | Much bigger: the table or something behind is in it. Set `scan.range`, hide the table or cut |
| `seen.middle` | 5 to 7 | About 3 is what 40 frames give: rough. Go over it once more, slowly |
| `seen.little_share` | 0.25 to 0.35 | More, or red on the object itself in the picture: go over it again; the picture with `show: "seen"` tells where |
| `open_edges.count`, `longest_mm` | One long edge at the bottom is normal for something on a table | Several long ones are holes: find them in pictures |
| `triangles` | 0 for points, more for a mesh | 0 after `model.mesh`: it is out of date, or `model.result` shows points |

`apart_mm` of a mesh: half of the scanned points are closer than `half`, 95 of 100 closer than `most`. `worst` stops
at 10 and is large with `"type": "watertight"` or `"clean"` when loose pieces were left out; `message` then says how much. If that is more
than crumbs, look at which pieces are gone before you save.

Points have no edges, so `open_edges` is 0 for them: to find holes, make a mesh with `{"type": "open"}` first.
A closed surface has `open_edges.count` 0, too. After filling all holes that says nothing about the scan, so judge
before: an edge of 150 mm on a thing of 90 mm means that a whole side is missing, not a hole.
`seen` is of the points, also while the mesh is shown, and without what was cut away.

Opening a long scan takes 15 to 40 seconds and refining it about as long: give `wait` a `timeout_s` of 120 or
more, and call it again when the time is up.

## Numbers in the state

- `problem`, under `scan`: why the last frame was not joined. Now and then is normal; for seconds on end the
  scanner is lost.
- `refined`, under `scan`: after refining. `apart_mm` is the mean distance between surfaces seen from different
  places; `together` the share that lies together. Around 0.4 mm and 0.94 is what the two scans measured so far gave.
  Compare with `apart_before_mm` and `together_before`: little change means that it was already well joined.
  Refining also finds places for frames that had none, so `frames` can grow a little.
  A much larger `apart_mm` that refining does not bring down means that something moved: scan again.
- `message`: what was said last, with `message_mark`: `good`, `look` (done, but there is something to know) or `bad` (not done, or wrong). "This scan got too big for ..." means that the whole
  model is now at coarser detail and scanning goes on; "is getting too big" comes before that.

## Pictures

Take at least `corner`, the opposite corner (`{"yaw": 210, "pitch": 35}`) and `top`.

- Surfaces are drawn from behind, too, a little as if you looked into a mould. A thing that was scanned only from
  the front therefore looks whole from the back. Look from `top` and `bottom` as well: an open shell shows there.
- `show: "shape"`: look for doubled surfaces (a wall that appears twice, a step where there is none). They
  mean that the scanner slipped. `scan.refine` often repairs it; otherwise scan again.
- `show: "seen"`: red spots need another pass, green ones are done.
- `show: "color"`: for the person; needs the colour light while scanning.
- Get closer with `centre` and `width_mm` to see details: at 0.2 mm per pixel the grain of the scan shows.

## While scanning

| What you see | Tell the person |
|---|---|
| Depth `middle_mm` below 230 | "A little further away" |
| Depth `middle_mm` above 700 | "Closer" |
| Depth `known_share` below 0.1 | "Point it at the object", or raise the brightness for a dark object |
| `left` with much red | Nothing; lower `scanner.brightness` |
| Lost for seconds | "Go back to where you already scanned, and hold still" |
| Lost again and again at the same place | There is nothing to follow there. Put a few objects or stickers around |
| Shiny, clear or deep black parts stay empty | Matt spray or powder if the object may have it, else it stays open |

## Measures

Compare one or two known measures with `model.measure`. Half a millimetre plus one time the detail is as
good as single points get. A measure at a sharp edge comes out a little short, since edges are rounded by
about the detail.
