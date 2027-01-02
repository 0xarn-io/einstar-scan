// Stereo matching on the graphics card. The same steps and numbers as in depth.rs; see
// there for the reasons. W, H, WORDS, P1, P2 and CENSUS_BITS are put in front of this file.
// Candidate disparities are handled four at a time: WORDS groups of four per pixel.

struct Params {
    d_min: i32,
    n: i32,
    layer: u32,
    stretch: f32,
    dx: i32,
    dy: i32,
    first: u32,
    /// Depth that may be further off than this gets a mark; 0 marks none.
    sure: f32,
    /// Pixels each row of the window lies further right than the one above.
    lean: f32,
}

const NONE: f32 = -1e6;
const UNKNOWN: f32 = 1e6;
const UNSURE: f32 = 1e4; // added to a disparity as its mark, as in depth.rs
const OUTSIDE: u32 = 255u; // the cost of candidates beyond n: never chosen
const VALID: u32 = 0x80000000u;

@group(0) @binding(0) var<uniform> params: Params;
/// The rectified left image, then the right one; negative outside the camera image.
@group(0) @binding(1) var<storage, read> images: array<f32>;
/// Left census, then the right one for each window. The top bit says it is valid.
@group(0) @binding(2) var<storage, read_write> census: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> cost: array<u32>;
@group(0) @binding(4) var<storage, read_write> sums: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> right_best: array<i32>;
@group(0) @binding(6) var<storage, read_write> disparity: array<f32>;
@group(0) @binding(7) var<storage, read_write> refined: array<f32>;

@compute @workgroup_size(8, 8)
fn census_transform(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = i32(id.x);
    let y = i32(id.y);
    let out = params.layer * W * H + id.y * W + id.x;
    let plain = params.stretch == 1.0 && params.lean == 0.0;
    let next = select(1, 0, plain);
    let margin = i32(ceil(4.0 * params.stretch + 3.0 * abs(params.lean))) + next;
    census[out] = vec2(0u);
    if y < 3 || y + 3 >= i32(H) || x < margin || x >= i32(W) - margin {
        return;
    }
    let image = select(i32(W * H), 0, params.layer == 0u);
    let centre = images[image + y * i32(W) + x];
    var bits = vec2(0u);
    for (var j = -3; j <= 3; j++) {
        for (var i = -4; i <= 4; i++) {
            let at = f32(i) * params.stretch + f32(j) * params.lean;
            let f = at - floor(at);
            let k = image + (y + j) * i32(W) + x + i32(floor(at));
            let a = images[k];
            let b = images[k + next];
            if a < 0.0 || b < 0.0 {
                return;
            }
            let above = select(a * (1.0 - f) + b * f, a, plain) > centre && !(i == 0 && j == 0);
            bits = vec2(bits.x << 1u | u32(above), bits.y << 1u | bits.x >> 31u);
        }
    }
    census[out] = vec2(bits.x, bits.y | VALID);
}

@compute @workgroup_size(16, 8, 1)
fn matching_cost(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= WORDS {
        return;
    }
    let pixel = id.z * W + id.y;
    let l = census[pixel];
    var word = 0u;
    for (var lane = 0; lane < 4; lane++) {
        let i = i32(id.x) * 4 + lane;
        let xr = i32(id.y) - params.d_min - i;
        var c = CENSUS_BITS;
        if i >= params.n {
            c = OUTSIDE;
        } else if (l.y & VALID) == 0u {
            c = CENSUS_BITS / 2u;
        } else if xr >= 0 && xr < i32(W) {
            for (var layer = 1u; layer < LAYERS; layer++) {
                let r = census[layer * W * H + id.z * W + u32(xr)];
                if (r.y & VALID) != 0u {
                    let differing = countOneBits(l ^ r);
                    c = min(c, differing.x + differing.y);
                }
            }
        }
        word |= c << (8u * u32(lane));
    }
    cost[pixel * WORDS + id.x] = word;
}

/// Path costs of the previous and the current pixel, with one group of padding each side.
var<workgroup> line: array<array<vec4<u32>, WORDS + 2>, 2>;
/// The lowest path cost of the previous pixel, of this one, and a cleared one for the next.
var<workgroup> lowest: array<atomic<u32>, 3>;

/// One path direction: each workgroup follows one path across the image, all candidates
/// at once. Diagonal paths that leave at the side start again at the other side.
@compute @workgroup_size(WORDS)
fn follow_path(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) k: u32) {
    line[0][k + 1u] = vec4(OUTSIDE);
    line[1][k + 1u] = vec4(OUTSIDE);
    if k == 0u {
        for (var j = 0u; j < 2u; j++) {
            line[j][0] = vec4(OUTSIDE);
            line[j][WORDS + 1u] = vec4(OUTSIDE);
        }
        atomicStore(&lowest[1], 0xffffffffu);
    }
    let level = params.dy == 0;
    let steps = select(H, W, level);
    for (var s = 0u; s < steps; s++) {
        workgroupBarrier();
        var x: i32;
        var y: i32;
        if level {
            x = select(i32(W) - 1 - i32(s), i32(s), params.dx > 0);
            y = i32(group.x);
        } else {
            x = (i32(group.x) + params.dx * i32(s) + i32(W)) % i32(W);
            y = select(i32(H) - 1 - i32(s), i32(s), params.dy > 0);
        }
        let begins = s == 0u || (params.dx > 0 && x == 0) || (params.dx < 0 && x == i32(W) - 1);
        let at = (u32(y) * W + u32(x)) * WORDS + k;
        var v = unpack4xU8(cost[at]);
        if !begins {
            let before = s & 1u;
            let same = line[before][k + 1u];
            let below = vec4(line[before][k].w, same.xyz);
            let above = vec4(same.yzw, line[before][k + 2u].x);
            let floor = atomicLoad(&lowest[s % 3u]);
            v += min(min(same, min(below, above) + P1), vec4(floor + P2)) - floor;
        }
        line[(s + 1u) & 1u][k + 1u] = v;
        atomicMin(&lowest[(s + 1u) % 3u], min(min(v.x, v.y), min(v.z, v.w)));
        if k == 0u {
            atomicStore(&lowest[(s + 2u) % 3u], 0xffffffffu);
        }
        let sum = vec2(v.x | v.y << 16u, v.z | v.w << 16u);
        if params.first == 1u {
            sums[at] = sum;
        } else {
            sums[at] += sum;
        }
    }
}

fn four(pixel: u32, k: u32) -> vec4<u32> {
    let s = sums[pixel * WORDS + k];
    return vec4(s.x & 0xffffu, s.x >> 16u, s.y & 0xffffu, s.y >> 16u);
}

fn one(pixel: u32, i: i32) -> u32 {
    let s = sums[pixel * WORDS + u32(i) / 4u];
    let half = select(s.y, s.x, (i & 2) == 0);
    return select(half >> 16u, half & 0xffffu, (i & 1) == 0);
}

/// The best left match of each right pixel, for the consistency check.
@compute @workgroup_size(32)
fn match_right(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    if id.x >= W {
        return;
    }
    var best = 0xffffffffu;
    var best_at = 0;
    // Neighbours walk along the left pixels together, so they read the same memory.
    let start = i32(group.x * 32u) + params.d_min;
    for (var x = max(start, 0); x < min(start + 31 + params.n, i32(W)); x++) {
        let i = x - params.d_min - i32(id.x);
        if i >= 0 && i < params.n {
            let v = one(id.y * W + u32(x), i);
            if v < best {
                best = v;
                best_at = i;
            }
        }
    }
    right_best[id.y * W + id.x] = best_at;
}

@compute @workgroup_size(8, 8)
fn pick(@builtin(global_invocation_id) id: vec3<u32>) {
    let pixel = id.y * W + id.x;
    disparity[pixel] = NONE;
    if (census[pixel].y & VALID) == 0u {
        return;
    }
    var best = 0xffffffffu;
    var i = 0;
    for (var k = 0u; k < WORDS; k++) {
        let v = four(pixel, k);
        let low = min(min(v.x, v.y), min(v.z, v.w));
        if low < best {
            best = low;
            i = i32(k) * 4 + select(select(select(3, 2, v.z == low), 1, v.y == low), 0, v.x == low);
        }
    }
    if i == 0 || i + 1 >= params.n {
        return;
    }
    let xr = i32(id.x) - params.d_min - i;
    if xr < 0 || xr >= i32(W) {
        return;
    }
    let right = id.y * W + u32(xr);
    if (census[W * H + right].y & VALID) == 0u || abs(right_best[right] - i) > 1 {
        return;
    }
    var second = 0xffffffffu;
    for (var k = 0u; k < WORDS; k++) {
        let away = abs(vec4<i32>(i32(k) * 4) + vec4(0, 1, 2, 3) - i);
        let v = select(vec4(0xffffffffu), four(pixel, k), away > vec4(1));
        second = min(second, min(min(v.x, v.y), min(v.z, v.w)));
    }
    if f32(best) * 1.1 > f32(second) {
        return;
    }
    let a = f32(one(pixel, i - 1));
    let c = f32(one(pixel, i + 1));
    let curve = a - 2.0 * f32(best) + c;
    let sub = select(0.0, (a - c) / (2.0 * curve), curve > 0.0);
    disparity[pixel] = f32(params.d_min + i) + sub;
}

/// The first look at a pixel takes a square of 11 x 11 around it, the second one of 15 x 15
/// whose pixels count less the further out they are (see `Look` in depth.rs).
const FIRST: i32 = 5;
const SECOND: i32 = 7;
const MOST: i32 = (2 * SECOND + 1) * (2 * SECOND + 1);
const SPREAD: f32 = 3.2;

@compute @workgroup_size(8, 8)
fn refine(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.y * W + id.x;
    let coarse = disparity[at];
    refined[at] = coarse;
    if coarse != NONE {
        refined[at] = refine_at(i32(id.x), i32(id.y), coarse, false).x;
    }
}

/// The second look, from what the first one found. The result is in `disparity`.
@compute @workgroup_size(8, 8)
fn refine_again(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.y * W + id.x;
    let found = refined[at];
    disparity[at] = found;
    if found != NONE {
        let better = refine_at(i32(id.x), i32(id.y), found, true);
        disparity[at] = select(better.x + UNSURE, better.x, params.sure == 0.0 || better.y <= params.sure);
    }
}

/// The disparity, and how far off it may be as the pixels around it have it.
fn refine_at(x: i32, y: i32, coarse: f32, again: bool) -> vec2<f32> {
    let reach = select(FIRST, SECOND, again);
    if x < reach || y < reach || x + reach >= i32(W) || y + reach >= i32(H) {
        return vec2(coarse, UNKNOWN);
    }
    var near: array<vec4<f32>, MOST>; // i, j, left, how much it counts
    var n = 0;
    var s = vec3(0.0); // i, j, d
    var ss = vec3(0.0); // ii, ij, jj
    var sd = vec2(0.0); // id, jd
    for (var j = -reach; j <= reach; j++) {
        for (var i = -reach; i <= reach; i++) {
            let k = (y + j) * i32(W) + x + i;
            var d = 0.0;
            if again {
                d = refined[k] - coarse;
            } else {
                d = disparity[k] - coarse;
            }
            let l = images[k];
            let p = vec2(f32(i), f32(j));
            if abs(d) < 1.0 + 0.8 * max(abs(p.x), abs(p.y)) && l >= 0.0 {
                near[n] = vec4(p, l, select(1.0, exp(-dot(p, p) / (2.0 * SPREAD * SPREAD)), again));
                n += 1;
                s += vec3(p, d);
                ss += vec3(p.x * p.x, p.x * p.y, p.y * p.y);
                sd += p * d;
            }
        }
    }
    if n < (2 * reach + 1) * (2 * reach + 1) / 3 {
        return vec2(coarse, UNKNOWN);
    }
    let c = f32(n);
    let q = ss - vec3(s.x * s.x, s.x * s.y, s.y * s.y) / c;
    let e = sd - s.xy * s.z / c;
    let plane = q.x * q.z - q.y * q.y;
    if plane < 1.0 {
        return vec2(coarse, UNKNOWN);
    }
    let g = vec2(e.x * q.z - e.y * q.y, e.y * q.x - e.x * q.y) / plane;
    let start = coarse + (s.z - g.x * s.x - g.y * s.y) / c;
    var d = start;
    for (var round = 0; round < 4; round++) {
        var used = 0;
        var m = 0.0;
        var a = vec3(0.0); // l, r, g
        var b = vec3(0.0); // rr, rg, gg
        var h = vec3(0.0); // lr, lg, ll
        for (var t = 0; t < n; t++) {
            let p = near[t];
            let xr = f32(x) + p.x - (d + dot(g, p.xy));
            if !(xr >= 1.0 && xr < f32(W - 2u)) {
                continue;
            }
            let whole = i32(xr);
            let f = xr - f32(whole);
            let k = i32(W * H) + (y + i32(p.y)) * i32(W) + whole;
            let r = vec4(images[k - 1], images[k], images[k + 1], images[k + 2]);
            if any(r < vec4(0.0)) {
                continue;
            }
            // A curve through the four pixels: a straight line between two of them blurs, more so
            // halfway, and pulls the result towards whole pixels.
            let c1 = (r.z - r.x) / 2.0;
            let c2 = r.x - 2.5 * r.y + 2.0 * r.z - r.w / 2.0;
            let c3 = 1.5 * (r.y - r.z) + (r.w - r.x) / 2.0;
            let v = ((c3 * f + c2) * f + c1) * f + r.y;
            let slope = (3.0 * c3 * f + 2.0 * c2) * f + c1;
            used += 1;
            m += p.w;
            a += p.w * vec3(p.z, v, slope);
            b += p.w * vec3(v * v, v * slope, slope * slope);
            h += p.w * p.z * vec3(v, slope, p.z);
        }
        if f32(used) < c * 0.8 {
            return vec2(coarse, UNKNOWN);
        }
        let rr = b.x - a.y * a.y / m;
        let rg = b.y - a.y * a.z / m;
        let gg = b.z - a.z * a.z / m;
        let lr = h.x - a.x * a.y / m;
        let lg = h.y - a.x * a.z / m;
        let ll = h.z - a.x * a.x / m;
        let det = rr * gg - rg * rg;
        if det <= 0.0 || gg < m {
            return vec2(coarse, UNKNOWN);
        }
        let gain = (lr * gg - lg * rg) / det;
        if gain < 0.2 {
            return vec2(coarse, UNKNOWN);
        }
        let moved = -(lg * rr - lr * rg) / det / gain;
        let shift = clamp(moved, -0.5, 0.5);
        d += shift;
        if abs(d - start) > 1.0 {
            return vec2(coarse, UNKNOWN);
        }
        if abs(shift) < 0.02 {
            return vec2(d, sqrt(max(ll - gain * lr + gain * moved * lg, 0.0) / max(m - 3.0, 1.0) * rr / det) / gain);
        }
    }
    return vec2(coarse, UNKNOWN);
}
