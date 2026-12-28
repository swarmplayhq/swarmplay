// The new frame. Each pixel tries the motions of the four cells around it, and "didn't move", and
// takes the one under which the two frames agree best there; then reads both frames along it.
// Written as packed pixels to a buffer, copied to the swapchain's image as they are: that works for
// every 32-bit format, where storage images don't.
@group(0) @binding(0) var last: texture_2d<f32>;
@group(0) @binding(1) var next: texture_2d<f32>;
@group(0) @binding(2) var last_small: texture_2d<f32>;
@group(0) @binding(3) var next_small: texture_2d<f32>;
@group(0) @binding(4) var smp: sampler;
@group(0) @binding(5) var flow: texture_2d<f32>;
struct Stats { cut: u32, error: f32 }
@group(0) @binding(6) var<storage, read> stats: Stats;
@group(0) @binding(7) var<storage, read_write> pixels: array<u32>;

fn pack(c: vec3<f32>) -> u32 {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    switch p.mode & 3u {
        case 0u: { return pack4x8unorm(vec4<f32>(v, 1.0)); }
        case 1u: { return pack4x8unorm(vec4<f32>(v.bgr, 1.0)); }
        default: {
            let u = vec3<u32>(v * 1023.0 + 0.5);
            if (p.mode & 3u) == 2u { return u.r | (u.g << 10u) | (u.b << 20u) | (3u << 30u); }
            return u.b | (u.g << 10u) | (u.r << 20u) | (3u << 30u);
        }
    }
}

// How unlike the two frames are at `at`, along v (the half-size frames: a little of its surroundings).
fn differ(at: vec2<f32>, v: vec2<f32>) -> f32 {
    let a = at - v * p.t;
    let b = at + v * (1.0 - p.t);
    var sum = 0.0;
    for (var i = 0; i < 2; i++) {
        let o = vec2<f32>(1.5, 1.5) * f32(i * 2 - 1);
        let d = textureSampleLevel(last_small, smp, (a + o) / p.size, 0.0).rgb - textureSampleLevel(next_small, smp, (b + o) / p.size, 0.0).rgb;
        sum += dot(abs(d), vec3<f32>(1.0, 0.5, 0.5));
    }
    // What came from outside the picture proves nothing.
    let out = any(a < vec2<f32>(0.0)) || any(b < vec2<f32>(0.0)) || any(a > p.size) || any(b > p.size);
    return sum * 0.5 + select(0.0, 0.03, out);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.w || id.y >= p.h { return; }
    let i = id.y * p.w + id.x;
    let at = vec2<f32>(id.xy) + 0.5;
    let uv = at / p.size;
    let still_a = textureSampleLevel(last, smp, uv, 0.0).rgb;
    let still_b = textureSampleLevel(next, smp, uv, 0.0).rgb;
    if stats.cut != 0u { pixels[i] = pack(select(still_a, still_b, p.t >= 0.5)); return; }

    // The four cells around, and how near each is.
    let g = at / (4.0 * p.texel) - 0.5;
    let base = floor(g);
    let f = g - base;
    let top = vec2<i32>(textureDimensions(flow)) - 1;
    var v: array<vec2<f32>, 4>;
    var w: array<f32, 4>;
    var best = vec2<f32>(0.0);
    var low = 1e9;
    for (var k = 0; k < 4; k++) {
        let o = vec2<i32>(k & 1, k >> 1u);
        v[k] = textureLoad(flow, clamp(vec2<i32>(base) + o, vec2<i32>(0), top), 0).xy;
        let near = mix(1.0 - f, f, vec2<f32>(o));
        w[k] = near.x * near.y;
        let c = differ(at, v[k]) - 0.01 * w[k];
        if c < low { low = c; best = v[k]; }
    }
    // The same pixel in both frames: the HUD, text, a still background. Checked on the frames
    // themselves, so a thin letter over a moving scene stays where it is.
    let same = dot(abs(still_a - still_b), vec3<f32>(0.333));
    if same < 0.012 && differ(at, vec2<f32>(0.0)) < low + 0.02 {
        pixels[i] = pack(mix(still_a, still_b, p.t));
        return;
    }
    // Between cells that move alike, the motion in between: no steps from block to block.
    var sum = vec2<f32>(0.0);
    var n = 0.0;
    for (var k = 0; k < 4; k++) {
        if length(v[k] - best) < 4.0 + 0.1 * length(best) { sum += v[k] * (w[k] + 0.001); n += w[k] + 0.001; }
    }
    let m = sum / max(n, 0.001);
    let pa = at - m * p.t;
    let pb = at + m * (1.0 - p.t);
    let a = textureSampleLevel(last, smp, pa / p.size, 0.0).rgb;
    let b = textureSampleLevel(next, smp, pb / p.size, 0.0).rgb;
    // Where they disagree (something appeared or went behind), one of them rather than a ghost of both.
    let apart = smoothstep(0.08, 0.3, dot(abs(a - b), vec3<f32>(0.333)));
    var blend = mix(p.t, select(0.0, 1.0, p.t >= 0.5), apart);
    if any(pa < vec2<f32>(0.0)) || any(pa > p.size) { blend = 1.0; }
    else if any(pb < vec2<f32>(0.0)) || any(pb > p.size) { blend = 0.0; }
    pixels[i] = pack(mix(a, b, blend));
}
