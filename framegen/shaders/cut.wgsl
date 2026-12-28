// Another scene (a cut, a menu opening): when most of the picture found nothing like itself in the
// last frame, the new frame repeats one of the two instead of blending them.
@group(0) @binding(0) var flow: texture_2d<f32>;
struct Stats { cut: u32, error: f32 }
@group(0) @binding(1) var<storage, read_write> stats: Stats;

@compute @workgroup_size(1)
fn main() {
    var lost = 0.0;
    var sum = 0.0;
    for (var y = 0u; y < p.h; y++) {
        for (var x = 0u; x < p.w; x++) {
            let e = textureLoad(flow, vec2<u32>(x, y), 0).z;
            sum += e;
            if e > 0.09 { lost += 1.0; }
        }
    }
    let n = f32(p.w * p.h);
    stats.error = sum / n;
    stats.cut = select(0u, 1u, lost / n > 0.45);
}
