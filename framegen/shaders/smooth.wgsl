// A cell whose motion is nothing like its neighbours' takes the most typical one among them (the
// vector median of 3x3): single wrong blocks are what shows most in a made-up frame.
@group(0) @binding(0) var rough: texture_2d<f32>;
@group(0) @binding(1) var flow: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.w || id.y >= p.h { return; }
    let top = vec2<i32>(i32(p.w), i32(p.h)) - 1;
    var n: array<vec4<f32>, 9>;
    for (var i = 0; i < 9; i++) {
        n[i] = textureLoad(rough, clamp(vec2<i32>(id.xy) + vec2<i32>(i % 3, i / 3) - 1, vec2<i32>(0), top), 0);
    }
    var best = n[4];
    var low = 1e9;
    for (var i = 0; i < 9; i++) {
        var sum = select(0.0, -p.texel, i == 4);
        for (var j = 0; j < 9; j++) { sum += min(length(n[i].xy - n[j].xy), 8.0 * p.texel); }
        if sum < low { low = sum; best = n[i]; }
    }
    textureStore(flow, id.xy, vec4<f32>(best.xy, n[4].z, 0.0));
}
