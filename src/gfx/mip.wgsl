// Downsample one mip level into the next (box filter via bilinear sampling).

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VOut {
    var out: VOut;
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    out.pos = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // Premultiply while averaging so transparent pixels don't bleed dark fringes.
    let dims = vec2<f32>(textureDimensions(src, 0));
    let o = 0.25 / dims;
    var acc = vec4<f32>(0.0);
    for (var i = 0; i < 4; i = i + 1) {
        let off = vec2<f32>(select(-o.x, o.x, (i & 1) == 1), select(-o.y, o.y, (i & 2) == 2));
        let s = textureSample(src, samp, in.uv + off);
        acc = acc + vec4<f32>(s.rgb * s.a, s.a);
    }
    acc = acc * 0.25;
    if (acc.a > 0.0) {
        return vec4<f32>(acc.rgb / acc.a, acc.a);
    }
    return vec4<f32>(0.0);
}
