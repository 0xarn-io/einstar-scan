// The scanned space as a grid of points on the graphics card. Each holds the distance to
// the nearest surface (a "truncated signed distance"), averaged over frames. Only what is
// near a surface is stored: the grid is divided into bricks of 8 x 8 x 8 points, taken
// from pools when a depth image first shows a surface there. Where the bricks are is known
// tile by tile (8 x 8 x 8 bricks), again only for tiles that have some.
// Put in front of this file: TILES (per side), BLOCKS (most tiles in use), MOST (most bricks
// there can ever be), ROW (bricks per row of workgroups, two groups each), CHUNK (bricks per
// pool), and `value_at`, `put_value`, `tint_at` and `put_tint`, which know the pools.
// Lengths are in millimetres.

struct Params {
    /// Grid space into the scanner's view, or the other way round when casting rays.
    pose: mat4x4<f32>,
    /// Scanner's view into the colour camera.
    to_color: mat4x4<f32>,
    /// Focal length and centre of the depth image; the largest distance kept.
    lens: vec4<f32>,
    color_lens: vec4<f32>,
    /// k1 k2 p1 p2, then k3, the grid spacing, the least weight shown, and how much smaller a
    /// distance is in the coarser grid the model is changed to.
    distortion: vec4<f32>,
    more: vec4<f32>,
    /// Depth image size, colour image size (0 without one).
    size: vec4<u32>,
    /// Ray image size, depth pixels per ray, room for corners.
    rays: vec4<u32>,
    /// Tiles whose corners are wanted, from the first to before the second. The third is 0 for
    /// all; otherwise only those that changed, and of the ones without new surface those
    /// whose turn, the fourth, it is out of so many.
    tiles: vec4<u32>,
    /// Bricks there is room for now; when making the grid coarser, bricks there were and
    /// how many are left.
    room: vec4<u32>,
    /// Times a place in grid space, and the last added: no bricks are taken for what gives 0 or less.
    above: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> depth: array<f32>;
/// How squarely the scanner sees each pixel, 0 to 1; 0 leaves the pixel out.
@group(0) @binding(2) var<storage, read> facing: array<f32>;
@group(0) @binding(3) var<storage, read> colors: array<u32>;
/// Surface point and normal seen by each ray; w is 0 where there is none.
@group(0) @binding(4) var<storage, read_write> seen: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> corners: array<vec4<u32>>;
struct Store {
    /// Corners found, bricks and tiles taken; all can exceed the room there is.
    corners: atomic<u32>,
    used: atomic<u32>,
    blocks: atomic<u32>,
    /// Bricks chosen for the next step.
    picked: atomic<u32>,
    /// Pixels that show something beyond the sides of the grid.
    outside: atomic<u32>,
    /// Workgroups that go through the bricks chosen.
    groups: array<u32, 3>,
    /// For every tile a bit: its surface may have changed since the marks were cleared.
    changed: array<atomic<u32>, TILES * TILES * TILES / 32u>,
    /// The same for surface that was not there before.
    fresh: array<atomic<u32>, TILES * TILES * TILES / 32u>,
    /// Place of every brick taken, ten bits per axis.
    list: array<u32, MOST>,
    /// Where in the pools it is, plus 1; 0 means that this is the same as its number here.
    spot: array<u32, MOST>,
    /// Numbers of the bricks chosen.
    choice: array<u32, MOST>,
    /// For every tile, the number of its block in the table plus 1; 0 is none.
    tiles: array<atomic<u32>, TILES * TILES * TILES>,
    /// For every brick of a tile, its spot plus 1; 0 is none.
    table: array<atomic<u32>>,
}
@group(0) @binding(6) var<storage, read_write> store: Store;

/// Grid points per side, of a tile and of the grid.
const TILE: u32 = 64u;
const N: u32 = TILES * TILE;
const NONE: u32 = 0xffffffffu;

const WEIGHT_UNIT: f32 = 128.0;
const MOST_WEIGHT: f32 = 60.0;
const MOST_TINT: f32 = 24.0;

fn spacing() -> f32 { return params.more.y; }
fn cut() -> f32 { return params.lens.w; }
fn tile_of(p: vec3<u32>) -> u32 {
    let t = p / TILE;
    return (t.z * TILES + t.y) * TILES + t.x;
}
/// Where in the table a brick is in its tile's block.
fn slot(brick: vec3<u32>) -> u32 {
    let l = brick & vec3(7u);
    return (l.z * 8u + l.y) * 8u + l.x;
}
/// The spot of a brick plus 1, or 0. Outside the grid there is none.
fn brick_at(brick: vec3<u32>) -> u32 {
    if any(brick >= vec3(TILES * 8u)) {
        return 0u;
    }
    let block = atomicLoad(&store.tiles[tile_of(brick * 8u)]);
    if block == 0u {
        return 0u;
    }
    return atomicLoad(&store.table[(block - 1u) * 512u + slot(brick)]);
}
/// Where a grid point is stored, or NONE.
fn index(p: vec3<u32>) -> u32 {
    let brick = brick_at(p >> vec3(3u));
    let l = p & vec3(7u);
    return select((brick - 1u) * 512u + (l.z * 8u + l.y) * 8u + l.x, NONE, brick == 0u);
}
/// The eight cells from a grid point on.
fn cells_at(p: vec3<u32>) -> array<u32, 8> {
    var out: array<u32, 8>;
    if all((p & vec3(7u)) < vec3(7u)) {
        // All in one brick.
        let first = index(p);
        if first != NONE {
            for (var k = 0u; k < 8u; k++) {
                out[k] = value_at(first + (k & 1u) + ((k >> 1u) & 1u) * 8u + (k >> 2u) * 64u);
            }
        }
        return out;
    }
    for (var k = 0u; k < 8u; k++) {
        let i = index(p + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u));
        if i != NONE {
            out[k] = value_at(i);
        }
    }
    return out;
}
fn packed(brick: vec3<u32>) -> u32 { return brick.x | brick.y << 10u | brick.z << 20u; }
fn unpacked(place: u32) -> vec3<u32> { return vec3(place & 1023u, (place >> 10u) & 1023u, place >> 20u); }
/// The spot of the nth brick taken, plus 1.
fn spot_of(n: u32) -> u32 { return select(store.spot[n], n + 1u, store.spot[n] == 0u); }
/// The grid point a thread works on when going through the chosen bricks; NONE past the last.
fn point_of(group: vec3<u32>, local: vec3<u32>) -> vec3<u32> {
    let half = group.y * ROW * 2u + group.x;
    if (half >> 1u) >= atomicLoad(&store.picked) {
        return vec3(NONE);
    }
    return unpacked(store.list[store.choice[half >> 1u]]) * 8u + local + vec3(0u, 0u, (half & 1u) * 4u);
}
fn is_changed(tile: u32) -> bool { return (atomicLoad(&store.changed[tile >> 5u]) & (1u << (tile & 31u))) != 0u; }
fn set_changed(tile: u32) {
    if !is_changed(tile) {
        atomicOr(&store.changed[tile >> 5u], 1u << (tile & 31u));
    }
}
fn set_fresh(tile: u32) {
    if (atomicLoad(&store.fresh[tile >> 5u]) & (1u << (tile & 31u))) == 0u {
        atomicOr(&store.fresh[tile >> 5u], 1u << (tile & 31u));
    }
}
fn is_wanted(tile: u32) -> bool {
    if tile < params.tiles.x || tile >= params.tiles.y {
        return false;
    }
    // Blocks of 4 by 4 by 4 tiles go together: with every tile the ones beside it are made anew.
    let block = tile & ~(3u * (1u + TILES + TILES * TILES));
    let its_turn = ((block * 0x9e3779b1u) >> 16u) % max(params.tiles.z, 1u) == params.tiles.w;
    return params.tiles.z == 0u || (is_changed(tile) && (its_turn || (atomicLoad(&store.fresh[tile >> 5u]) & (1u << (tile & 31u))) != 0u));
}
/// Notes that the value at a grid point is another one now, or `fresh` surface. It counts for
/// the eight cubes around it, which can be in different tiles.
fn mark(p: vec3<u32>, fresh: bool) {
    let edge = select(vec3(0u), vec3(1u), (p % TILE == vec3(0u)) & (p > vec3(0u)));
    for (var k = 0u; k < 8u; k++) {
        let o = vec3(k & 1u, (k >> 1u) & 1u, k >> 2u);
        if any(o > edge) {
            continue;
        }
        set_changed(tile_of(p - o));
        if fresh {
            set_fresh(tile_of(p - o));
        }
    }
}
fn distance_of(cell: u32) -> f32 { return max(f32(i32(cell << 16u) >> 16u) / 32767.0, -1.0); }
fn weight_of(cell: u32) -> f32 { return f32(cell >> 16u) / WEIGHT_UNIT; }

/// Pixel of the colour camera that sees a point of the scanner's view.
fn color_pixel(p: vec3<f32>) -> vec2<f32> {
    let c = (params.to_color * vec4(p, 1.0)).xyz;
    let m = c.xy / c.z;
    let k = params.distortion;
    let r2 = dot(m, m);
    let radial = 1.0 + r2 * (k.x + r2 * (k.y + r2 * params.more.x));
    let d = m * radial + vec2(2.0 * k.z * m.x * m.y + k.w * (r2 + 2.0 * m.x * m.x), k.z * (r2 + 2.0 * m.y * m.y) + 2.0 * k.w * m.x * m.y);
    return d * params.color_lens.xy + params.color_lens.zw;
}

/// Takes the tile a brick is in, if nobody has.
fn open_tile(brick: vec3<u32>) {
    let t = tile_of(brick * 8u);
    // Whoever changes the 0 gets to fill it in.
    if atomicLoad(&store.tiles[t]) != 0u || !atomicCompareExchangeWeak(&store.tiles[t], 0u, NONE).exchanged {
        return;
    }
    let block = atomicAdd(&store.blocks, 1u);
    atomicStore(&store.tiles[t], select(0u, block + 1u, block < BLOCKS));
}
/// Takes a brick, if nobody has. Its tile has to be there.
fn take(brick: vec3<u32>) {
    let block = atomicLoad(&store.tiles[tile_of(brick * 8u)]);
    if block == 0u {
        return;
    }
    let i = (block - 1u) * 512u + slot(brick);
    if atomicLoad(&store.table[i]) != 0u || !atomicCompareExchangeWeak(&store.table[i], 0u, NONE).exchanged {
        return;
    }
    let number = atomicAdd(&store.used, 1u);
    if number < params.room.x {
        store.list[number] = packed(brick);
        atomicStore(&store.table[i], spot_of(number));
    } else {
        atomicStore(&store.table[i], 0u);
    }
}

/// Goes through the bricks around what a pixel of the depth image shows.
fn around(id: vec2<u32>, taking: bool) {
    if any(id >= params.size.xy) {
        return;
    }
    let pixel = id.y * params.size.x + id.x;
    let d = depth[pixel];
    if d <= 0.0 || facing[pixel] <= 0.0 {
        return;
    }
    let ray = vec3((vec2<f32>(id) - params.lens.yz) / params.lens.x, 1.0);
    let turn = transpose(mat3x3(params.pose[0].xyz, params.pose[1].xyz, params.pose[2].xyz));
    let at = turn * (ray * d - params.pose[3].xyz) / spacing();
    if dot(params.above.xyz, at * spacing()) + params.above.w <= 0.0 {
        return;
    }
    let way = turn * normalize(ray);
    if !taking && (any(at < vec3(0.0)) || any(at >= vec3(f32(N)))) {
        atomicAdd(&store.outside, 1u);
    }
    // On slanted surfaces what is kept reaches further along the ray.
    let reach = cut() / spacing() / max(facing[pixel], 0.25) + 1.5;
    for (var t = -reach; t <= reach; t += 2.0) {
        let p = at + way * t;
        if any(p < vec3(0.0)) || any(p >= vec3(f32(N))) {
            continue;
        }
        let brick = vec3<u32>(p) >> vec3(3u);
        if !taking {
            open_tile(brick);
        } else if atomicLoad(&store.used) < params.room.x + ROW {
            // When all are taken, do not even count further.
            take(brick);
        }
    }
}
/// Takes the tiles around what a depth image shows, then the bricks.
@compute @workgroup_size(8, 8)
fn open(@builtin(global_invocation_id) id: vec3<u32>) { around(id.xy, false); }
@compute @workgroup_size(8, 8)
fn reserve(@builtin(global_invocation_id) id: vec3<u32>) { around(id.xy, true); }

/// How many bricks there are.
fn taken() -> u32 { return min(atomicLoad(&store.used), params.room.x); }
fn choose(number: u32) { store.choice[atomicAdd(&store.picked, 1u)] = number; }

/// Chooses the bricks that may be in the depth image. The others need no work.
@compute @workgroup_size(64)
fn pick_seen(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= taken() {
        return;
    }
    // A ball around the brick, a little larger than needed.
    let middle = (params.pose * vec4((vec3<f32>(unpacked(store.list[id.x]) * 8u) + 3.5) * spacing(), 1.0)).xyz;
    let ball = 6.2 * spacing() + 0.1;
    if middle.z + ball < 50.0 {
        return;
    }
    let f = params.lens.x;
    let low = params.lens.yz + 1.5;
    let high = vec2<f32>(params.size.xy) + 0.5 - params.lens.yz;
    // How far beyond each side of the picture it is.
    let left = -(middle.xy * f + middle.z * low) / sqrt(f * f + low * low);
    let right = (middle.xy * f - middle.z * high) / sqrt(f * f + high * high);
    if any(left > vec2(ball)) || any(right > vec2(ball)) {
        return;
    }
    choose(id.x);
}

/// Chooses the bricks in the tiles that are wanted.
@compute @workgroup_size(64)
fn pick_wanted(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= taken() {
        return;
    }
    if is_wanted(tile_of(unpacked(store.list[id.x]) * 8u)) {
        choose(id.x);
    }
}
@compute @workgroup_size(1)
fn count_groups() {
    let bricks = atomicLoad(&store.picked);
    store.groups = array(2u * min(bricks, ROW), (bricks + ROW - 1u) / ROW, 1u);
}

// Changing the whole model to a grid with twice the spacing, when there is no room left for
// more bricks. The new grid's points are every other point of the old one, as if the frames
// had been blended into it from the start. Eight old bricks become one, which stays where
// the first of them is. `corners` holds the new list meanwhile: place, spot, old place.

/// Lists the new bricks from the front and the spots that become free from the back.
@compute @workgroup_size(64)
fn list_coarser(@builtin(global_invocation_id) id: vec3<u32>) {
    let count = params.room.y;
    if id.x >= count {
        return;
    }
    let place = unpacked(store.list[id.x]);
    let octant = (place.x & 1u) + (place.y & 1u) * 2u + (place.z & 1u) * 4u;
    let low = place & vec3(~1u);
    var first = true;
    for (var k = 0u; k < octant; k++) {
        first = first && brick_at(low + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u)) == 0u;
    }
    let entry = vec4(packed(place >> vec3(1u)), spot_of(id.x), packed(low), 0u);
    if first {
        corners[atomicAdd(&store.picked, 1u)] = entry;
    } else {
        corners[count - 1u - atomicAdd(&store.outside, 1u)] = entry;
    }
}

var<workgroup> thinned: array<vec2<u32>, 512>;

/// Fills the new bricks.
@compute @workgroup_size(8, 8, 4)
fn fill_coarser(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let brick = group.y * ROW + group.x;
    let inside = brick < params.room.z;
    let entry = corners[min(brick, params.room.y - 1u)];
    for (var half = 0u; half < 2u; half++) {
        let p = local + vec3(0u, 0u, half * 4u);
        let i = index(unpacked(entry.z) * 8u + p * 2u);
        var both = vec2(0u);
        if inside && i != NONE {
            let old = value_at(i);
            if (old >> 16u) != 0u {
                both.x = (u32(i32(round(distance_of(old) * params.more.w * 32767.0))) & 0xffffu) | (old & 0xffff0000u);
            }
            both.y = tint_at(i);
        }
        thinned[(p.z * 8u + p.y) * 8u + p.x] = both;
    }
    workgroupBarrier();
    storageBarrier();
    for (var half = 0u; half < 2u && inside; half++) {
        let k = ((local.z + half * 4u) * 8u + local.y) * 8u + local.x;
        put_value((entry.y - 1u) * 512u + k, thinned[k].x);
        put_tint((entry.y - 1u) * 512u + k, thinned[k].y);
    }
}

/// Empties the spots that became free.
@compute @workgroup_size(8, 8, 4)
fn empty_free(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let brick = params.room.z + group.y * ROW + group.x;
    if brick >= params.room.y {
        return;
    }
    for (var half = 0u; half < 2u; half++) {
        let i = (corners[brick].y - 1u) * 512u + half * 256u + local;
        put_value(i, 0u);
        put_tint(i, 0u);
    }
}

/// Takes over the new list and takes the tiles for it, then enters the bricks in the table.
@compute @workgroup_size(64)
fn list_again(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.room.y {
        return;
    }
    store.list[id.x] = corners[id.x].x;
    store.spot[id.x] = corners[id.x].y;
    if id.x < params.room.z {
        let place = unpacked(corners[id.x].x);
        open_tile(place);
        set_changed(tile_of(place * 8u));
    }
}
@compute @workgroup_size(64)
fn enter_again(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.room.z {
        return;
    }
    let place = unpacked(store.list[id.x]);
    let block = atomicLoad(&store.tiles[tile_of(place * 8u)]);
    if block != 0u {
        atomicStore(&store.table[(block - 1u) * 512u + slot(place)], store.spot[id.x]);
    }
}

/// Blends one depth image into the bricks.
@compute @workgroup_size(8, 8, 4)
fn blend(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let id = point_of(group, local);
    if id.x == NONE {
        return;
    }
    let p = (params.pose * vec4(vec3<f32>(id) * spacing(), 1.0)).xyz;
    if p.z < 50.0 {
        return;
    }
    let at = vec2<i32>(round(p.xy / p.z * params.lens.x + params.lens.yz));
    if any(at < vec2(0)) || any(at >= vec2<i32>(params.size.xy)) {
        return;
    }
    let pixel = u32(at.y) * params.size.x + u32(at.x);
    let d = depth[pixel];
    // Below 0 only the empty space well in front of the surface counts, not the surface. What is
    // only a little off is more likely the same thing, and would be pushed back bit by bit.
    let square = abs(facing[pixel]);
    if d <= 0.0 || square <= 0.0 {
        return;
    }
    // Distance along the ray, then across the surface.
    let away = (d - p.z) * length(p) / p.z * square;
    if away < -cut() || (facing[pixel] < 0.0 && away < max(cut(), 20.0)) {
        return;
    }
    let value = min(away / cut(), 1.0);
    // Depth gets less exact with the square of the distance, and on slanted surfaces.
    let near = 300.0 / d;
    let weight = clamp(near * near * square * square, 0.02, 2.0);
    let i = index(id);
    let old = value_at(i);
    let had = weight_of(old);
    let total = had + weight;
    let mixed = (distance_of(old) * had + value * weight) / total;
    let now = (u32(i32(round(mixed * 32767.0))) & 0xffffu) | u32(round(min(total, MOST_WEIGHT) * WEIGHT_UNIT)) << 16u;
    if now != old {
        put_value(i, now);
        // Corners are shown from a weight of 1, so near the surface that is when one appears.
        // Only one point in 512 counts, spread so that a flat piece has some however it lies.
        mark(id, ((id.x + 19u * id.y + 83u * id.z) & 511u) == 0u && had < 1.0 && weight_of(now) >= 1.0 && abs(mixed) * cut() < 2.0 * spacing());
    }

    if params.size.z == 0u || abs(away) > cut() {
        return;
    }
    let c = vec2<i32>(round(color_pixel(p)));
    if any(c < vec2(0)) || any(c >= vec2<i32>(params.size.zw)) {
        return;
    }
    let coloured = tint_at(i);
    let before = unpack4x8unorm(coloured);
    let tint = unpack4x8unorm(colors[u32(c.y) * params.size.z + u32(c.x)]).rgb;
    let was = before.a * 255.0 / 8.0;
    // The stored weight counts in eighths; 0 means no colour yet.
    let sum = was + weight;
    let shade = pack4x8unorm(vec4((before.rgb * was + tint * weight) / sum, max(min(sum, MOST_TINT) * 8.0, 1.0) / 255.0));
    if shade != coloured {
        put_tint(i, shade);
        mark(id, false);
    }
}

/// Distance between the grid points around `p` (in grid steps); y is 0 if too few of them
/// are known. A surface seen only once has pinholes, which the points around them fill.
fn sample(p: vec3<f32>) -> vec2<f32> {
    if any(p < vec3(0.0)) || any(p >= vec3(f32(N - 1u))) {
        return vec2(1.0, 0.0);
    }
    let base = vec3<u32>(p);
    let f = p - vec3<f32>(base);
    var sum = 0.0;
    var known = 0.0;
    var cells = cells_at(base);
    for (var k = 0u; k < 8u; k++) {
        let o = vec3(k & 1u, (k >> 1u) & 1u, k >> 2u);
        let cell = cells[k];
        if (cell >> 16u) != 0u {
            let w = select(1.0 - f, f, o == vec3(1u));
            sum += distance_of(cell) * w.x * w.y * w.z;
            known += w.x * w.y * w.z;
        }
    }
    if known < 0.5 {
        return vec2(1.0, 0.0);
    }
    return vec2(sum / known, 1.0);
}

/// What the scanner would see of the model from a given place.
@compute @workgroup_size(8, 8)
fn cast_rays(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.rays.xy) {
        return;
    }
    let out = (id.y * params.rays.x + id.x) * 2u;
    seen[out] = vec4(0.0);
    seen[out + 1u] = vec4(0.0);
    let pixel = vec2<f32>(id.xy * params.rays.z);
    let through = normalize(vec3((pixel - params.lens.yz) / params.lens.x, 1.0));
    // In grid steps from here on.
    let start = params.pose[3].xyz / spacing();
    let way = (params.pose * vec4(through, 0.0)).xyz;
    let safe = select(way, vec3(1e-6), abs(way) < vec3(1e-6));
    let a = -start / safe;
    let b = (vec3(f32(N - 1u)) - start) / safe;
    let enter = min(a, b);
    let leave = max(a, b);
    var t = max(max(enter.x, max(enter.y, enter.z)), 50.0 / spacing());
    let end = min(leave.x, min(leave.y, leave.z));
    let coarse = 0.8 * cut() / spacing();
    var before = 0.0; // the last known distance, 0 if there is none
    var step = coarse;
    for (; t < end; t += step) {
        let q = vec3<u32>(clamp(start + way * t + 0.5, vec3(0.0), vec3(f32(N - 1u))));
        let block = atomicLoad(&store.tiles[tile_of(q)]);
        var brick = 0u;
        if block != 0u {
            brick = atomicLoad(&store.table[(block - 1u) * 512u + slot(q >> vec3(3u))]);
        }
        if brick == 0u {
            // On to where the ray leaves this empty tile or brick.
            let size = select(8u, TILE, block == 0u);
            let next = (vec3<f32>(q / size) + select(vec3(0.0), vec3(1.0), way > vec3(0.0))) * f32(size) - 0.5;
            let exits = (next - (start + way * t)) / safe;
            before = 0.0;
            step = max(min(exits.x, min(exits.y, exits.z)), 0.0) + 0.05;
            continue;
        }
        let l = q & vec3(7u);
        let cell = value_at((brick - 1u) * 512u + (l.z * 8u + l.y) * 8u + l.x);
        if (cell >> 16u) == 0u {
            before = 0.0;
            step = coarse;
            continue;
        }
        let value = distance_of(cell);
        if value < 0.0 {
            // Only a crossing from outside is a surface; else this is its back.
            if before <= 0.0 {
                return;
            }
            break;
        }
        before = value;
        // Slow down near a surface.
        step = max(value * cut() / spacing() * 0.8, 0.7);
    }
    if t >= end || before <= 0.0 {
        return;
    }
    var low = t - step;
    var high = t;
    var at_low = sample(start + way * low);
    var at_high = sample(start + way * high);
    for (var k = 0; k < 4; k++) {
        if at_low.y == 0.0 || at_high.y == 0.0 || at_low.x < 0.0 {
            return;
        }
        if at_high.x > 0.0 {
            // The nearest grid point crossed a little before the surface between them.
            low = high;
            at_low = at_high;
            high += 0.5;
            at_high = sample(start + way * high);
            continue;
        }
        let middle = low + (high - low) * at_low.x / max(at_low.x - at_high.x, 1e-6);
        let here = sample(start + way * middle);
        if here.x > 0.0 {
            low = middle;
            at_low = here;
        } else {
            high = middle;
            at_high = here;
        }
    }
    if at_low.y == 0.0 || at_high.y == 0.0 || at_low.x < 0.0 || at_high.x > 0.0 {
        return;
    }
    let p = start + way * (low + (high - low) * at_low.x / max(at_low.x - at_high.x, 1e-6));
    var normal: vec3<f32>;
    // Over less than a millimetre the direction is mostly noise. The first of `tiles` asks for
    // smooth ones.
    let apart = select(1.0, max(1.0, 1.0 / spacing()), params.tiles.x != 0u);
    for (var k = 0; k < 3; k++) {
        var d = vec3(0.0);
        d[k] = apart;
        var up = sample(p + d);
        var down = sample(p - d);
        if up.y == 0.0 || down.y == 0.0 {
            // At the edge of the model only what is closest is known.
            d[k] = 1.0;
            up = sample(p + d);
            down = sample(p - d);
        }
        if up.y == 0.0 || down.y == 0.0 {
            return;
        }
        normal[k] = (up.x - down.x) / d[k];
    }
    if dot(normal, way) >= 0.0 {
        return;
    }
    seen[out] = vec4(p * spacing(), 1.0);
    seen[out + 1u] = vec4(normalize(normal), 1.0);
}

/// Finds the mesh corners: one in every cube of eight grid points that the surface passes
/// through. Packed: x and y; z and the direction the surface faces; colour and, for the
/// cube's three edges at its first point, whether and which way the surface crosses them;
/// and how well it was seen: 4 for every frame taken squarely from 300 mm. The upper three
/// bytes of that are for places beyond 16 bits: more of x, y and z.
@compute @workgroup_size(8, 8, 4)
fn find_corners(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let id = point_of(group, local);
    if any(id >= vec3(N - 1u)) {
        return;
    }
    let least = u32(params.more.z * WEIGHT_UNIT);
    var v: array<f32, 8>;
    var seen_well = MOST_WEIGHT;
    var below = 0u;
    var cells = cells_at(id);
    for (var k = 0u; k < 8u; k++) {
        let cell = cells[k];
        if (cell >> 16u) < max(least, 1u) {
            return;
        }
        v[k] = distance_of(cell);
        seen_well = min(seen_well, weight_of(cell));
        below += u32(v[k] < 0.0);
    }
    if below == 0u || below == 8u {
        return;
    }
    var sum = vec3(0.0);
    var crossings = 0.0;
    var normal = vec3(0.0);
    for (var axis = 0u; axis < 3u; axis++) {
        let bit = 1u << axis;
        for (var k = 0u; k < 8u; k++) {
            if (k & bit) != 0u {
                continue;
            }
            let a = v[k];
            let b = v[k | bit];
            normal[axis] += b - a;
            if (a < 0.0) != (b < 0.0) {
                var p = vec3(f32(k & 1u), f32((k >> 1u) & 1u), f32(k >> 2u));
                p[axis] = a / (a - b);
                sum += p;
                crossings += 1.0;
            }
        }
    }
    let at = atomicAdd(&store.corners, 1u);
    if at >= params.rays.w {
        return;
    }
    // 1/32 of a grid step; the corner stays inside its cube.
    let p = id * 32u + min(vec3<u32>(sum / crossings * 32.0 + 0.5), vec3(31u));
    var edges = 0u;
    for (var axis = 0u; axis < 3u; axis++) {
        let b = v[1u << axis];
        if (v[0] < 0.0) != (b < 0.0) {
            edges |= select(1u, 2u, v[0] < 0.0) << (2u * axis);
        }
    }
    var tint = vec4(0.0);
    for (var k = 0u; k < 8u; k++) {
        let t = unpack4x8unorm(tint_at(index(id + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u))));
        tint += vec4(t.rgb * t.a, t.a);
    }
    let shade = select(vec3(0.0), tint.rgb / max(tint.a, 1e-6), tint.a > 0.0);
    // Direction folded onto a square, a byte per side.
    let n = normal / max(abs(normal.x) + abs(normal.y) + abs(normal.z), 1e-9);
    var flat = n.xy;
    if n.z < 0.0 {
        flat = (1.0 - abs(n.yx)) * select(vec2(-1.0), vec2(1.0), n.xy >= vec2(0.0));
    }
    let direction = vec2<u32>(round((flat * 0.5 + 0.5) * 255.0));
    let more = p >> vec3(16u);
    corners[at] = vec4((p.x & 0xffffu) | p.y << 16u, (p.z & 0xffffu) | direction.x << 16u | direction.y << 24u, (pack4x8unorm(vec4(shade, 0.0)) & 0xffffffu) | edges << 24u, u32(seen_well * 4.0) | more.x << 8u | more.y << 16u | more.z << 24u);
}
