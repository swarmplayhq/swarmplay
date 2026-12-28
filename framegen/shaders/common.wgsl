// What every pass is told (src/engine.rs, Params: the same 32 bytes).
struct Params {
    // The frame's size, in pixels.
    size: vec2<f32>,
    // How many of the frame's pixels a texel of this level covers.
    texel: f32,
    // When the new frame is, from the last one (0) to the game's newest (1).
    t: f32,
    // The pass's own switches.
    mode: u32,
    // The size of what's written: texels, cells or pixels.
    w: u32,
    h: u32,
    pad: u32,
}
var<immediate> p: Params;
