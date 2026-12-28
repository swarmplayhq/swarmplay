// One level of a frame's pyramid from the level above. The first (mode 1) reads the frame itself and
// turns its colours into brightness and two colour differences (YCoCg): motion is mostly searched
// by brightness, and colour settles what brightness can't.
@group(0) @binding(0) var above: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@group(0) @binding(2) var level: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.w || id.y >= p.h { return; }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(f32(p.w), f32(p.h));
    let c = textureSampleLevel(above, smp, uv, 0.0).rgb;
    var o = c;
    if p.mode == 1u {
        o = vec3<f32>(dot(c, vec3<f32>(0.25, 0.5, 0.25)), 0.5 * (c.r - c.b) + 0.5, dot(c, vec3<f32>(-0.25, 0.5, -0.25)) + 0.5);
    }
    textureStore(level, id.xy, vec4<f32>(o, 1.0));
}
