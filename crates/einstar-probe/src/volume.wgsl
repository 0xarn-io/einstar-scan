// The scanned space as a grid of points on the graphics card. Each holds the distance to
// the nearest surface (a "truncated signed distance"), averaged over frames. Only what is
// near a surface is stored: the grid is divided into bricks of 8 x 8 x 8 points, taken
// from a pool when a depth image first shows a surface there.
// BRICKS (per side), POOL (most bricks) and ROW (bricks per row of workgroups, two groups
// each) are put in front of this file. Lengths are in millimetres.

struct Params {
    /// Grid space into the scanner's view, or the other way round when casting rays.
    pose: mat4x4<f32>,
    /// Scanner's view into the colour camera.
    to_color: mat4x4<f32>,
    /// Focal length and centre of the depth image; the largest distance kept.
    lens: vec4<f32>,
    color_lens: vec4<f32>,
    /// k1 k2 p1 p2, then k3, the grid spacing, the least weight shown, unused.
    distortion: vec4<f32>,
    more: vec4<f32>,
    /// Depth image size, colour image size (0 without one).
    size: vec4<u32>,
    /// Ray image size, depth pixels per ray, room for corners.
    rays: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> depth: array<f32>;
/// How squarely the scanner sees each pixel, 0 to 1; 0 leaves the pixel out.
@group(0) @binding(2) var<storage, read> facing: array<f32>;
@group(0) @binding(3) var<storage, read> colors: array<u32>;
/// Low half: signed distance; high half: weight.
@group(0) @binding(4) var<storage, read_write> cells: array<u32>;
/// Colour in the low three bytes, its weight in the top one.
@group(0) @binding(5) var<storage, read_write> tints: array<u32>;
/// Surface point and normal seen by each ray; w is 0 where there is none.
@group(0) @binding(6) var<storage, read_write> seen: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> corners: array<vec4<u32>>;
struct Store {
    /// Corners found and bricks taken; both can exceed the room there is.
    corners: atomic<u32>,
    used: atomic<u32>,
    /// Place of every brick taken, a byte per axis.
    list: array<u32, POOL>,
    /// For every place, the number of its brick plus 1; 0 is none.
    table: array<atomic<u32>>,
}
@group(0) @binding(8) var<storage, read_write> store: Store;

/// Grid points per side.
const N: u32 = BRICKS * 8u;
const NONE: u32 = 0xffffffffu;

const WEIGHT_UNIT: f32 = 128.0;
const MOST_WEIGHT: f32 = 60.0;
const MOST_TINT: f32 = 24.0;

fn spacing() -> f32 { return params.more.y; }
fn cut() -> f32 { return params.lens.w; }
fn slot(brick: vec3<u32>) -> u32 { return (brick.z * BRICKS + brick.y) * BRICKS + brick.x; }
/// Where a grid point is stored, or NONE.
fn index(p: vec3<u32>) -> u32 {
    let brick = atomicLoad(&store.table[slot(p >> vec3(3u))]);
    let l = p & vec3(7u);
    return select((brick - 1u) * 512u + (l.z * 8u + l.y) * 8u + l.x, NONE, brick == 0u);
}
fn cell_at(p: vec3<u32>) -> u32 {
    let i = index(p);
    if i == NONE {
        return 0u;
    }
    return cells[i];
}
/// The grid point a thread works on when going through the bricks; NONE past the last.
fn point_of(group: vec3<u32>, local: vec3<u32>) -> vec3<u32> {
    let half = group.y * ROW * 2u + group.x;
    let brick = half >> 1u;
    if brick >= min(atomicLoad(&store.used), POOL) {
        return vec3(NONE);
    }
    let place = store.list[brick];
    return vec3(place & 255u, (place >> 8u) & 255u, place >> 16u) * 8u + local + vec3(0u, 0u, (half & 1u) * 4u);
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

/// Takes the bricks around what a depth image shows.
@compute @workgroup_size(8, 8)
fn reserve(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.size.xy) {
        return;
    }
    let pixel = id.y * params.size.x + id.x;
    let d = depth[pixel];
    if d <= 0.0 || facing[pixel] <= 0.0 {
        return;
    }
    let ray = vec3((vec2<f32>(id.xy) - params.lens.yz) / params.lens.x, 1.0);
    let turn = transpose(mat3x3(params.pose[0].xyz, params.pose[1].xyz, params.pose[2].xyz));
    let at = turn * (ray * d - params.pose[3].xyz) / spacing();
    let way = turn * normalize(ray);
    // On slanted surfaces what is kept reaches further along the ray.
    let reach = cut() / spacing() / max(facing[pixel], 0.25) + 1.5;
    for (var t = -reach; t <= reach; t += 2.0) {
        let p = at + way * t;
        if any(p < vec3(0.0)) || any(p >= vec3(f32(N))) {
            continue;
        }
        let brick = vec3<u32>(p) >> vec3(3u);
        let i = slot(brick);
        // When all are taken, do not even count further.
        if atomicLoad(&store.used) >= POOL + ROW {
            return;
        }
        // Whoever changes the 0 gets to fill in the brick.
        if atomicLoad(&store.table[i]) != 0u || !atomicCompareExchangeWeak(&store.table[i], 0u, NONE).exchanged {
            continue;
        }
        let number = atomicAdd(&store.used, 1u);
        if number < POOL {
            store.list[number] = brick.x | brick.y << 8u | brick.z << 16u;
            atomicStore(&store.table[i], number + 1u);
        } else {
            atomicStore(&store.table[i], 0u);
        }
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
    let square = facing[pixel];
    if d <= 0.0 || square <= 0.0 {
        return;
    }
    // Distance along the ray, then across the surface.
    let away = (d - p.z) * length(p) / p.z * square;
    if away < -cut() {
        return;
    }
    let value = min(away / cut(), 1.0);
    // Depth gets less exact with the square of the distance, and on slanted surfaces.
    let near = 300.0 / d;
    let weight = clamp(near * near * square * square, 0.02, 2.0);
    let i = index(id);
    let old = cells[i];
    let had = weight_of(old);
    let total = had + weight;
    let mixed = (distance_of(old) * had + value * weight) / total;
    cells[i] = (u32(i32(round(mixed * 32767.0))) & 0xffffu) | u32(round(min(total, MOST_WEIGHT) * WEIGHT_UNIT)) << 16u;

    if params.size.z == 0u || abs(away) > cut() {
        return;
    }
    let c = vec2<i32>(round(color_pixel(p)));
    if any(c < vec2(0)) || any(c >= vec2<i32>(params.size.zw)) {
        return;
    }
    let before = unpack4x8unorm(tints[i]);
    let tint = unpack4x8unorm(colors[u32(c.y) * params.size.z + u32(c.x)]).rgb;
    let was = before.a * 255.0 / 8.0;
    // The stored weight counts in eighths; 0 means no colour yet.
    let sum = was + weight;
    tints[i] = pack4x8unorm(vec4((before.rgb * was + tint * weight) / sum, max(min(sum, MOST_TINT) * 8.0, 1.0) / 255.0));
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
    for (var k = 0u; k < 8u; k++) {
        let o = vec3(k & 1u, (k >> 1u) & 1u, k >> 2u);
        let cell = cell_at(base + o);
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
        let i = index(q);
        if i == NONE {
            // On to where the ray leaves this empty brick.
            let next = (vec3<f32>(q >> vec3(3u)) + select(vec3(0.0), vec3(1.0), way > vec3(0.0))) * 8.0 - 0.5;
            let exits = (next - (start + way * t)) / safe;
            before = 0.0;
            step = max(min(exits.x, min(exits.y, exits.z)), 0.0) + 0.05;
            continue;
        }
        let cell = cells[i];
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
    for (var k = 0; k < 3; k++) {
        var d = vec3(0.0);
        d[k] = 1.0;
        let up = sample(p + d);
        let down = sample(p - d);
        if up.y == 0.0 || down.y == 0.0 {
            return;
        }
        normal[k] = up.x - down.x;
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
/// and how well it was seen: 4 for every frame taken squarely from 300 mm.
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
    for (var k = 0u; k < 8u; k++) {
        let cell = cell_at(id + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u));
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
        let t = unpack4x8unorm(tints[index(id + vec3(k & 1u, (k >> 1u) & 1u, k >> 2u))]);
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
    corners[at] = vec4(p.x | p.y << 16u, p.z | direction.x << 16u | direction.y << 24u, (pack4x8unorm(vec4(shade, 0.0)) & 0xffffffu) | edges << 24u, u32(seen_well * 4.0));
}
