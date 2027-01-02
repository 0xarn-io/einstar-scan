// Everything in the 3D view. Light and colours are the web page's, which follow SolidCraft
// (MIT OR Apache-2.0). Depth runs from 1 at the nearest to 0 at the farthest.

struct All {
    view: mat4x4f,
    level: mat4x4f,     // from the model to the world
    place: mat4x4f,     // from the scanner to the world
    to_color: mat4x4f,  // from the scanner to its colour camera
    back: vec4f,        // towards the viewer; w: how surfaces are coloured
    grid: vec4f,        // what the camera looks at; w: how far the grid reaches
    lens: vec4f,        // f, cx, cy of the depth picture; w: the grid's step
    range: vec4f,       // distances: red and blue, nearest and farthest used
    color_lens: vec4f,  // f and centre
    twist: vec4f,       // the colour lens's distortion, k1 k2 p1 p2
    more: vec4f,        // k3, colour picture's size, length of the scanner's lines
    size: vec4f,        // picture in pixels; a point's size at distance 1; the model's spacing
    slope: vec4f,       // half of the view at distance 1; nearest and farthest drawn
    line: vec4f,        // colour of the scanner's lines
    fine: vec4f,        // colours of the grid; w: how high it lies
    coarse: vec4f,
    cut: vec4f,         // the half left out to look inside: along xyz farther than w
    box_middle: vec4f,  // a box along its own sides; w: cosine of how it is turned
    box_half: vec4f,    // half of its size, 0 without one; w: sine
    eye: vec4f,         // where the camera is; w: 1 to show what is not scanned well enough
    few: vec4f,         // seen less than this is little, from this on well; what lies lower is the table
    object: vec4f,      // about where the object is; w: how far it reaches, 0 when that is not known
    aim: vec4f,         // the same for what the scanner is pointed at now
}
@group(0) @binding(0) var<uniform> scene: All;

const PLAIN = vec3f(0.596, 0.612, 0.635);

fn decode(c: vec3f) -> vec3f { return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c < vec3f(0.04045)); }
fn encode(v: vec3f) -> vec3f {
    let c = clamp(v, vec3f(0), vec3f(1));
    return select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c < vec3f(0.0031308));
}
// Studio light: a key over the shoulder, a fill from the eye and a sky from above.
fn lit(base: vec3f, normal: vec3f) -> vec4f {
    let back = scene.back.xyz;
    let n = select(normal, -normal, dot(normal, back) < 0);
    let key = normalize(back * 0.8 + vec3f(-0.3, 0.2, 0.6));
    let diff = max(dot(n, key), 0.0);
    let fill = max(dot(n, back), 0.0);
    let sky = mix(0.18, 0.42, n.z * 0.5 + 0.5);
    let rim = 0.04 + 0.2 * pow(1.0 - fill, 5.0);
    let shine = pow(max(dot(n, normalize(key + back)), 0.0), 40.0) * 0.12;
    return vec4f(encode(decode(base) * (0.41 * diff + 0.66 * sky + 0.2 * fill) + rim * sky) + shine, 1);
}
// The pictures already hold the light they were taken in, so they need less taken away.
fn lifted(c: vec3f) -> vec3f { return encode(decode(c) * 2.2); }
fn turned(m: mat4x4f, v: vec3f) -> vec3f { return (m * vec4f(v, 0)).xyz; }

// ---- The joined model: corners packed by the scanner program in 16 bytes.
struct Corner {
    @builtin(position) at: vec4f,
    @location(0) normal: vec3f,
    @location(1) color: vec3f,
    @location(2) world: vec3f,
    @location(3) weight: f32,
}
// What lies outside of the box would be cut away.
fn outside(p: vec3f) -> bool {
    let c = scene.box_middle.w;
    let s = scene.box_half.w;
    let own = vec3f(c * p.x + s * p.y, c * p.y - s * p.x, p.z);
    return scene.box_half.x > 0 && any(abs(own - scene.box_middle.xyz) > scene.box_half.xyz);
}
fn left_out(p: vec3f) -> bool { return dot(scene.cut.xyz, p) > scene.cut.w; }
// While one looks inside, what is seen from behind has another colour.
fn seen(in: Corner) -> vec3f {
    let behind = any(scene.cut.xyz != vec3f(0)) && dot(in.normal, scene.back.xyz) < 0;
    return select(in.color, mix(in.color, vec3f(0.86, 0.52, 0.3), 0.6), behind);
}
// How well a point was seen, from once to twenty times squarely from 300 mm.
fn rating(seen: f32) -> vec3f {
    let t = clamp(log(max(seen, 1.0)) / log(20.0), 0.0, 1.0) * 2.0;
    let fair = vec3f(0.95, 0.76, 0.31);
    if (t < 1) { return mix(vec3f(0.91, 0.32, 0.29), fair, t); }
    return mix(fair, vec3f(0.31, 0.69, 0.43), t - 1);
}
fn within(p: vec3f, ball: vec4f) -> f32 { return select(0.0, 1 - smoothstep(ball.w, ball.w * 1.25, distance(p, ball.xyz)), ball.w > 0); }
// What another pass would help, as colours over the model's own: orange where it was seen too
// little, and striped red on the inside of the surface. One sees that only through an opening where
// nothing was measured. Right at the outline the normals waver, so that is left out. The table is
// never told to have been seen too little, and nothing is told of the room around the object.
fn lacking(in: Corner, color: vec3f) -> vec3f {
    if (scene.eye.w == 0) { return color; }
    let turned_away = -dot(normalize(in.normal), normalize(scene.eye.xyz - in.world));
    let stripe = fract((in.at.x + in.at.y) / 16) < 0.5;
    let inside = select(vec3f(0.62, 0.04, 0.1), vec3f(0.93, 0.13, 0.2), stripe);
    let little = select(0.9 * (1 - smoothstep(scene.few.x, scene.few.y, in.weight)), 0.0, in.world.z < scene.few.z);
    var near = 1.0;
    if (scene.object.w > 0) { near = max(within(in.world, scene.object), within(in.world, scene.aim)); }
    return mix(mix(color, vec3f(0.98, 0.5, 0.08), little * near), inside, smoothstep(0.1, 0.25, turned_away) * near);
}
fn unpacked(corner: vec4u) -> Corner {
    let low = vec3u(corner.x & 0xffff, corner.x >> 16, corner.y & 0xffff);
    let high = vec3u(corner.w >> 8, corner.w >> 16, corner.w >> 24) & vec3u(0xff);
    let p = vec3f(low | high << vec3u(16)) * scene.size.w / 32;
    let o = vec2f(vec2u(corner.y >> 16 & 0xff, corner.y >> 24)) / 255 * 2 - 1;
    var n = vec3f(o, 1 - abs(o.x) - abs(o.y));
    if (n.z < 0) { n = vec3f((1 - abs(n.yx)) * select(vec2f(1), vec2f(-1), n.xy < vec2f(0)), n.z); }
    var out: Corner;
    out.normal = turned(scene.level, n);
    out.weight = f32(corner.w & 0xff) / 4;
    let mode = i32(scene.back.w);
    if (mode == 4) { out.color = rating(out.weight); }
    else if (mode == 5) { out.color = vec3f(vec3u(corner.z, corner.z >> 8, corner.z >> 16) & vec3u(0xff)) / 255; }
    else if (mode == 1) { out.color = lifted(vec3f(vec3u(corner.z, corner.z >> 8, corner.z >> 16) & vec3u(0xff)) / 255); }
    else { out.color = PLAIN; }
    let world = scene.level * vec4f(p, 1);
    out.world = world.xyz;
    out.at = scene.view * world;
    return out;
}
@vertex fn mesh(@location(0) corner: vec4u) -> Corner { return unpacked(corner); }
// A cloud's points are small squares: three times as big from the fifth vertex on and six times from
// the ninth on, for when only some of the points are drawn, which lie unevenly.
@vertex fn dot_(@location(0) corner: vec4u, @builtin(vertex_index) i: u32) -> Corner {
    var out = unpacked(corner);
    let pixels = clamp(scene.size.z * select(1.0, 1.5 * f32(1u << (i >> 2)), i > 3) / out.at.w, 1.5, 16.0);
    out.at += vec4f((vec2f(vec2u(i & 1, i >> 1 & 1)) * 2 - 1) * pixels / scene.size.xy * out.at.w, 0, 0);
    return out;
}
@fragment fn mesh_color(in: Corner) -> @location(0) vec4f {
    if (left_out(in.world)) { discard; }
    if (i32(scene.back.w) == 5) { return vec4f(in.color * min(0.6 + 0.45 * abs(dot(normalize(in.normal), scene.back.xyz)), 1.0), 1); }
    let color = lacking(in, seen(in));
    return lit(select(color, mix(color, vec3f(0.86, 0.2, 0.18), 0.75), outside(in.world)), normalize(in.normal));
}

// What is chosen: the same surface in another colour, a little nearer to the eye than what it
// lies on, and more so where that is drawn coarser.
@vertex fn chosen(@location(0) corner: vec4u, @builtin(instance_index) detail: u32) -> Corner {
    var out = unpacked(corner);
    let nearer = out.at + scene.view * vec4f(scene.back.xyz * scene.size.w * 0.25 * f32(1u << (detail * 2)), 0);
    if (nearer.w > 0) { out.at.z = nearer.z / nearer.w * out.at.w; }
    return out;
}
@fragment fn chosen_color(in: Corner) -> @location(0) vec4f {
    if (left_out(in.world)) { discard; }
    return vec4f(lit(vec3f(0.96, 0.66, 0.22), normalize(in.normal)).rgb, 0.72);
}

// ---- The latest depth picture: every six vertices are one of its squares, as two triangles.
@group(1) @binding(0) var depth: texture_2d<u32>;
@group(1) @binding(1) var colors: texture_2d<f32>;
@group(1) @binding(2) var smoothly: sampler;
struct Live {
    @builtin(position) at: vec4f,
    @location(0) normal: vec3f,
    @location(1) color_at: vec2f,
    @location(2) pixel: vec2f,
    @location(3) far: f32,
}
fn known(p: vec2i) -> f32 {
    return f32(textureLoad(depth, clamp(p, vec2i(0), vec2i(textureDimensions(depth)) - 1), 0).r) * 0.1;
}
fn point(p: vec2i, z: f32) -> vec3f { return vec3f((vec2f(p) - scene.lens.yz) * z / scene.lens.x, z); }
// Direction along the surface, from neighbours that belong to it.
fn along(p: vec2i, d: vec2i, z: f32) -> vec3f {
    let a = known(p - d);
    let b = known(p + d);
    let use_a = a > 0 && abs(a - z) < z * 0.03;
    let use_b = b > 0 && abs(b - z) < z * 0.03;
    return point(select(p, p + d, use_b), select(z, b, use_b)) - point(select(p, p - d, use_a), select(z, a, use_a));
}
@vertex fn live(@builtin(vertex_index) index: u32) -> Live {
    var corner = array(vec2i(0, 0), vec2i(0, 1), vec2i(1, 0), vec2i(1, 0), vec2i(0, 1), vec2i(1, 1));
    let width = i32(textureDimensions(depth).x) - 1;
    let cell = i32(index / 6);
    let n = index % 6;
    let origin = vec2i(cell % width, cell / width);
    let p = origin + corner[n];
    let first = n / 3 * 3;
    let z = vec3f(known(origin + corner[first]), known(origin + corner[first + 1]), known(origin + corner[first + 2]));
    let low = min(z.x, min(z.y, z.z));
    let high = max(z.x, max(z.y, z.z));
    var out: Live;
    // Do not stretch the surface over unknown depth or from an edge to the background.
    if (low <= scene.range.z || high >= scene.range.w || high - low > low * 0.012) {
        out.at = vec4f(2, 2, 2, 1);
        return out;
    }
    let mine = known(p);
    let q = point(p, mine);
    out.pixel = vec2f(p);
    out.normal = turned(scene.place, cross(along(p, vec2i(0, 3), mine), along(p, vec2i(3, 0), mine)));
    out.far = (mine - scene.range.x) / (scene.range.y - scene.range.x);
    let c = (scene.to_color * vec4f(q, 1)).xyz;
    var m = c.xy / c.z;
    let k = scene.twist;
    let r2 = dot(m, m);
    let radial = 1 + r2 * (k.x + r2 * (k.y + r2 * scene.more.x));
    m = m * radial + vec2f(2 * k.z * m.x * m.y + k.w * (r2 + 2 * m.x * m.x), k.z * (r2 + 2 * m.y * m.y) + 2 * k.w * m.x * m.y);
    out.color_at = (m * scene.color_lens.xy + scene.color_lens.zw + 0.5) / scene.more.yz;
    out.at = scene.view * scene.place * vec4f(q, 1);
    return out;
}
@fragment fn live_color(in: Live) -> @location(0) vec4f {
    let mode = i32(scene.back.w);
    var base = PLAIN;
    if (mode == 0) {
        let h = clamp(in.far, 0.0, 1.0) * 4;
        base = clamp(vec3f(2 - h, min(h, 4 - h), h - 2), vec3f(0.08), vec3f(0.92));
    }
    if (mode == 1 && all(in.color_at > vec2f(0)) && all(in.color_at < vec2f(1))) {
        base = lifted(textureSampleLevel(colors, smoothly, in.color_at, 0).rgb);
    }
    return lit(base, normalize(in.normal));
}
// How much of a circle around a point of the depth picture has no depth: half of it at an edge.
fn missing(at: vec2f, radius: f32) -> f32 {
    var sum = 0.0;
    for (var i = 0; i < 16; i++) {
        let a = f32(i) * 0.3927;
        let p = vec2i(floor(at + radius * vec2f(cos(a), sin(a)) + 0.5));
        let inside = all(p >= vec2i(0)) && all(p < vec2i(textureDimensions(depth)));
        let z = select(0.0, known(p), inside);
        if (z <= scene.range.z || z >= scene.range.w) { sum += 1.0 / 16; }
    }
    return sum;
}
// Over a model there is only a thin, soft line around what the scanner sees now, so that the
// model keeps its own look. The wide circle leaves out small holes and scattered bits.
@fragment fn live_mark(in: Live) -> @location(0) vec4f {
    let wide = missing(in.pixel, 14.0);
    let large = smoothstep(0.25, 0.4, wide) * (1 - smoothstep(0.6, 0.75, wide));
    let edge = smoothstep(0.15, 0.4, missing(in.pixel, 3.0));
    return vec4f(0.86, 0.9, 0.95, 0.5 * edge * large);
}

// ---- The table's grid, with the x and y axes in it.
struct Ground {
    @builtin(position) at: vec4f,
    @location(0) p: vec2f,
}
@vertex fn ground(@builtin(vertex_index) i: u32) -> Ground {
    var out: Ground;
    out.p = scene.grid.xy + (vec2f(vec2u(i & 1, i >> 1)) * 2 - 1) * scene.grid.w;
    // A little below the table, which is part of the scan.
    out.at = scene.view * vec4f(out.p, scene.fine.w - 1, 1);
    return out;
}
fn lines(p: vec2f, w: vec2f) -> f32 {
    let d = abs(fract(p - 0.5) - 0.5) / w;
    return 1 - min(min(d.x, d.y), 1.0);
}
@fragment fn ground_color(in: Ground) -> @location(0) vec4f {
    let w = fwidth(in.p);
    let step1 = scene.lens.w;
    let wide = max(w.x, w.y) / step1;
    let fade = 1 - smoothstep(0.35, 1.0, length(in.p - scene.grid.xy) / scene.grid.w);
    let fine = lines(in.p / step1, w / step1) * (1 - smoothstep(0.15, 0.5, wide));
    let coarse = lines(in.p / step1 / 10, w / step1 / 10) * (1 - smoothstep(0.15, 0.5, wide / 10));
    var c = vec4f(mix(scene.fine.rgb, scene.coarse.rgb, coarse), max(fine, coarse));
    c = mix(c, vec4f(220, 60, 60, 255) / 255, 1 - min(abs(in.p.y) / w.y / 1.2, 1.0));
    c = mix(c, vec4f(60, 170, 60, 255) / 255, 1 - min(abs(in.p.x) / w.x / 1.2, 1.0));
    return vec4f(c.rgb, c.a * fade);
}

// ---- Where the scanner is: lines from it to the corners of its picture, then the picture's edge.
@vertex fn scanner(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let z = scene.more.w;
    let corner = i / 2 + select(0u, i & 1, i >= 8);
    let c = vec2f(f32((corner + 1) / 2 % 2), f32(corner / 2 % 2));
    let size = vec2f(textureDimensions(depth));
    let p = vec4f((c * size - scene.lens.yz) * z / scene.lens.x, z, 1);
    return scene.view * scene.place * select(p, vec4f(0, 0, 0, 1), i < 8 && (i & 1) == 0);
}
@fragment fn scanner_color() -> @location(0) vec4f { return vec4f(scene.line.rgb, 1); }

// ---- Soft shadows where surfaces meet, from the depth of the picture.
@group(1) @binding(3) var depths: texture_depth_multisampled_2d;
@group(1) @binding(4) var picture: texture_2d<f32>;
@group(1) @binding(5) var shade: texture_2d<f32>;
@vertex fn full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(vec2u(i & 1, i >> 1)) * 4 - 1, 0, 1);
}
fn eye_point(pixel: vec2f) -> vec3f {
    let limit = vec2i(textureDimensions(depths)) - 1;
    let p = clamp(vec2i(pixel), vec2i(0), limit);
    let z = textureLoad(depths, p, 0);
    let clip = scene.slope.zw;
    let d = clip.x * clip.y / (clip.x + z * (clip.y - clip.x));
    return vec3f((pixel / scene.size.xy * 2 - 1) * scene.slope.xy * d, d);
}
@fragment fn shadows(@builtin(position) at: vec4f) -> @location(0) vec4f {
    if (textureLoad(depths, vec2i(at.xy), 0) <= 0) { return vec4f(1); }
    let radius = scene.grid.w * 0.016;
    let p = eye_point(at.xy);
    let r = eye_point(at.xy + vec2f(1, 0)) - p;
    let l = p - eye_point(at.xy - vec2f(1, 0));
    let u = eye_point(at.xy + vec2f(0, 1)) - p;
    let d = p - eye_point(at.xy - vec2f(0, 1));
    var n = normalize(cross(select(l, r, abs(r.z) < abs(l.z)), select(d, u, abs(u.z) < abs(d.z))));
    if (n.z > 0) { n = -n; }
    let cell = vec2i(at.xy) & vec2i(3);
    let turn = f32((cell.x * 5 + cell.y * 7 + cell.x * cell.y * 3) & 15) / 16;
    let size = min(radius / p.z / scene.slope.xy * 0.5, vec2f(0.15)) * scene.size.xy;
    var sum = 0.0;
    for (var i = 0; i < 24; i++) {
        let share = (f32(i) + turn) / 24;
        let angle = f32(i) * 2.399963 + turn * 6.2831853;
        let v = eye_point(at.xy + vec2f(cos(angle), sin(angle)) * share * size) - p;
        let far = dot(v, v);
        // In a flat view the eye is far away, whatever the size of things.
        let rise = dot(v, n) - min(0.0025 * p.z, 0.0015 * scene.grid.w);
        sum += max(rise, 0.0) / (far + 0.01 * radius * radius) * max(0.0, 1 - far / (radius * radius)) * radius;
    }
    return vec4f(clamp(1 - sum / 24 * 1.3, 0.0, 1.0));
}
struct Finished {
    @location(0) color: vec4f,
    @location(1) depth: f32,  // to find what is under the pointer
}
@fragment fn finish(@builtin(position) at: vec4f) -> Finished {
    let p = vec2i(at.xy);
    let limit = vec2i(textureDimensions(shade)) - 1;
    var sum = 0.0;
    for (var y = -1; y < 3; y++) { for (var x = -1; x < 3; x++) { sum += textureLoad(shade, clamp(p + vec2i(x, y), vec2i(0), limit), 0).r; } }
    return Finished(vec4f(textureLoad(picture, p, 0).rgb * mix(0.4, 1.0, sum / 16), 1), textureLoad(depths, p, 0));
}
