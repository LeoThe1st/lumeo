// Textured quads: an arbitrary parallelogram on screen (rotation / flips), a UV
// sub-rectangle, optional rounded corners and live colour adjustments.

struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

struct Draw {
    origin: vec2<f32>,
    axis_x: vec2<f32>,
    axis_y: vec2<f32>,
    uv0: vec2<f32>,
    uv1: vec2<f32>,
    size: vec2<f32>,
    // x: corner radius, y: opacity, z: flags (1 = opaque, 2 = adjust, 4 = curve, 8 = colour table, 16 = show clipping), w: unused
    misc: vec4<f32>,
    // x: exposure (EV), y: contrast, z: saturation, w: gamma
    adj: vec4<f32>,
    // x: temperature, y: tint, z: highlights, w: shadows
    adj2: vec4<f32>,
    // 256 entry tone curve packed 4 per vec4
    curve: array<vec4<f32>, 64>,
};
@group(1) @binding(0) var<uniform> d: Draw;
@group(2) @binding(0) var tex: texture_2d<f32>;
@group(2) @binding(1) var samp: sampler;
// image colour space -> monitor colour space
@group(3) @binding(0) var cube: texture_3d<f32>;
@group(3) @binding(1) var cube_samp: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VOut {
    var out: VOut;
    let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
    let p = d.origin + c.x * d.axis_x + c.y * d.axis_y;
    out.pos = vec4<f32>(p / g.screen * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = mix(d.uv0, d.uv1, c);
    out.local = c * d.size;
    return out;
}

fn sd_round_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(half.x, half.y));
    let q = abs(p) - half + vec2<f32>(rr);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

fn curve_at(v: f32) -> f32 {
    let x = clamp(v, 0.0, 1.0) * 255.0;
    let i0 = u32(floor(x));
    let i1 = min(i0 + 1u, 255u);
    let f = x - f32(i0);
    let a = d.curve[i0 / 4u][i0 % 4u];
    let b = d.curve[i1 / 4u][i1 % 4u];
    return mix(a, b, f);
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2));
}
fn to_gamma(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
}

// Must match `edit::adjust_pixel` on the CPU side.
fn adjust(c_in: vec3<f32>) -> vec3<f32> {
    var c = to_linear(c_in);
    c = c * exp2(d.adj.x);
    // temperature / tint (simple white balance shift)
    c = c * vec3<f32>(1.0 + d.adj2.x * 0.3, 1.0 + d.adj2.y * 0.3, 1.0 - d.adj2.x * 0.3);
    c = to_gamma(c);
    // shadows / highlights
    let l0 = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    let sh = d.adj2.w * (1.0 - smoothstep(0.0, 0.5, l0)) * 0.5;
    let hi = d.adj2.z * smoothstep(0.5, 1.0, l0) * 0.5;
    c = c + vec3<f32>(sh + hi);
    // contrast around mid grey
    c = (c - vec3<f32>(0.5)) * (1.0 + d.adj.y) + vec3<f32>(0.5);
    // saturation
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = mix(vec3<f32>(l), c, 1.0 + d.adj.z);
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    // gamma
    c = pow(c, vec3<f32>(1.0 / max(d.adj.w, 0.01)));
    return c;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    var c = textureSample(tex, samp, in.uv);
    let flags = u32(d.misc.z + 0.5);
    if ((flags & 1u) != 0u) {
        c.a = 1.0;
    }
    var rgb = c.rgb;
    if ((flags & 2u) != 0u) {
        rgb = adjust(rgb);
    }
    if ((flags & 4u) != 0u) {
        rgb = vec3<f32>(curve_at(rgb.r), curve_at(rgb.g), curve_at(rgb.b));
    }
    // judged before the monitor's colours come in: this is what gets saved
    if ((flags & 16u) != 0u) {
        if (max(rgb.r, max(rgb.g, rgb.b)) >= 254.5 / 255.0) {
            return vec4<f32>(0.95, 0.12, 0.12, 1.0) * d.misc.y;
        }
        if (max(rgb.r, max(rgb.g, rgb.b)) <= 0.5 / 255.0) {
            return vec4<f32>(0.15, 0.35, 1.0, 1.0) * d.misc.y;
        }
    }
    if ((flags & 8u) != 0u) {
        let n = f32(textureDimensions(cube).x);
        let p = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * ((n - 1.0) / n) + vec3<f32>(0.5 / n);
        rgb = textureSampleLevel(cube, cube_samp, p, 0.0).rgb;
    }
    var a = c.a * d.misc.y;
    if (d.misc.x > 0.0) {
        let half = d.size * 0.5;
        let dist = sd_round_box(in.local - half, half, d.misc.x);
        a = a * clamp(0.5 - dist, 0.0, 1.0);
    }
    return vec4<f32>(rgb * a, a);
}
