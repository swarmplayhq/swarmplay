// The motion at one level, a vector per cell of 4x4 texels, as seen from the frame halfway: the
// vector v for which the last frame at x - v/2 looks like the newest at x + v/2. Vectors are in the
// frame's pixels at every level. Starts from what the coarser level found around the cell (or, at
// the coarsest, from a search all around) and refines it.
@group(0) @binding(0) var last: texture_2d<f32>;
@group(0) @binding(1) var next: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var coarse: texture_2d<f32>;
@group(0) @binding(4) var flow: texture_storage_2d<rgba16float, write>;

// Four by four samples over 8x8 texels, each the mean of four texels.
fn cost(at: vec2<f32>, v: vec2<f32>) -> f32 {
    var sum = 0.0;
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let q = at + (vec2<f32>(f32(x), f32(y)) * 2.0 - 3.0) * p.texel;
            let a = textureSampleLevel(last, smp, (q - v * 0.5) / p.size, 0.0).rgb;
            let b = textureSampleLevel(next, smp, (q + v * 0.5) / p.size, 0.0).rgb;
            sum += dot(abs(a - b), vec3<f32>(1.0, 0.5, 0.5));
        }
    }
    return sum / 16.0;
}

// Between motions that look as good, the shorter one and the one its surroundings have.
const FAR: f32 = 0.0012;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.w || id.y >= p.h { return; }
    let at = (vec2<f32>(id.xy) * 4.0 + 2.0) * p.texel;
    var best = vec2<f32>(0.0);
    var raw = cost(at, best);
    var low = raw - 0.002;
    if p.mode == 1u {
        for (var y = -3; y <= 3; y++) {
            for (var x = -3; x <= 3; x++) {
                let v = vec2<f32>(f32(x), f32(y)) * p.texel;
                let r = cost(at, v);
                let c = r + FAR * length(v) / p.texel;
                if c < low { low = c; raw = r; best = v; }
            }
        }
    } else {
        let dims = vec2<i32>(textureDimensions(coarse));
        let here = vec2<i32>(id.xy / 2u);
        // The coarser cell this one is in, and the three on the side it's nearest to.
        let side = vec2<i32>(id.xy & vec2<u32>(1u)) * 2 - 1;
        for (var i = 0; i < 4; i++) {
            let cell = clamp(here + side * vec2<i32>(i & 1, i >> 1u), vec2<i32>(0), dims - 1);
            let v = textureLoad(coarse, cell, 0).xy;
            let r = cost(at, v);
            if r < low { low = r; raw = r; best = v; }
        }
    }
    let from_here = best;
    var stride = p.texel;
    for (var pass_ = 0; pass_ < 3; pass_++) {
        let centre = best;
        for (var i = 0; i < 4; i++) {
            let s = f32((i & 1) * 2 - 1) * stride;
            let v = centre + select(vec2<f32>(0.0, s), vec2<f32>(s, 0.0), i < 2);
            let r = cost(at, v);
            let c = r + FAR * length(v - from_here) / p.texel;
            if c < low { low = c; raw = r; best = v; }
        }
        // The same step again when it moved (up to a diagonal), else a finer one.
        if all(best == centre) || pass_ > 0 { stride *= 0.5; }
    }
    textureStore(flow, id.xy, vec4<f32>(best, raw, 0.0));
}
