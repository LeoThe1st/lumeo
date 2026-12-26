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
    // x: corner radius, y: opacity, z: flags (1 = opaque, 2 = adjust, 4 = curve, 8 = colour table, 16 = show clipping, 32 = detail), w: unused
    misc: vec4<f32>,
    // x: exposure (EV), y: contrast, z: saturation, w: gamma
    adj: vec4<f32>,
    // x: temperature, y: tint, z: highlights, w: shadows
    adj2: vec4<f32>,
    // x: sharpness, y: noise reduction, z, w: what is noise in brightness and colour
    detail: vec4<f32>,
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

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);

fn alike(d2: f32, k: f32) -> f32 {
    let t = max(1.0 - d2 * k, 0.0);
    return t * t;
}

// Must match detail.rs. `scale`: pixels of the picture for one on screen. In a
// reduced picture there is less to do, since its noise is averaged already.
fn detail(c0: vec3<f32>, uv: vec2<f32>, scale: f32) -> vec3<f32> {
    let by = max(scale, 1.0);
    let sharp = d.detail.x / by;
    let noise = d.detail.y / by;
    let texel = by / vec2<f32>(textureDimensions(tex, 0));
    let lod = log2(by);
    let l0 = dot(c0, LUMA);

    // what the others are compared with, and what sharpening needs
    var ref3 = vec3<f32>(0.0);
    var soft = 0.0;
    var soft_w = 0.0;
    var lo = 1.0;
    var hi = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let o = vec2<f32>(f32(x), f32(y));
            let s = textureSampleLevel(tex, samp, uv + o * texel, lod).rgb;
            let l = dot(s, LUMA);
            let g = exp(-dot(o, o) / 2.0);
            soft += l * g;
            soft_w += g;
            if (abs(x) <= 1 && abs(y) <= 1) {
                ref3 += s * (0.25 / f32(1u << u32(abs(x) + abs(y))));
                lo = min(lo, l);
                hi = max(hi, l);
            }
        }
    }
    var rgb = c0;
    var now = l0;
    let part = min(noise * 4.0, 1.0);
    if (noise > 0.0) {
        let around = mix(c0, ref3, 0.5);
        let kl = 1.0 / (d.detail.z * d.detail.z);
        let kc = 1.0 / (d.detail.w * d.detail.w);
        var wl = 0.0;
        var sl = 0.0;
        var wc = 0.0;
        var sc = vec3<f32>(0.0);
        for (var y = -3; y <= 3; y++) {
            for (var x = -3; x <= 3; x++) {
                let o = vec2<f32>(f32(x), f32(y));
                let s = textureSampleLevel(tex, samp, uv + o * texel, lod);
                let l = dot(s.rgb, LUMA);
                let e = s.rgb - around;
                let dl = dot(e, LUMA);
                let dc = e - vec3<f32>(dl);
                let same = exp(-dot(o, o) / 6.5) * s.a * alike(dot(dc, dc), kc);
                let a = same * alike(dl * dl, kl);
                let b = same * alike(dl * dl, kl * 0.25);
                wl += a;
                sl += a * l;
                wc += b;
                sc += b * (s.rgb - vec3<f32>(l));
            }
        }
        if (wl > 1e-4 && wc > 1e-4) {
            now = mix(l0, sl / wl, part);
            rgb = vec3<f32>(now) + mix(c0 - vec3<f32>(l0), sc / wc, part);
        }
    }
    if (sharp > 0.0) {
        var e = l0 - soft / soft_w;
        e = sign(e) * max(abs(e) - 0.35 * d.detail.z * part, 0.0);
        let to = clamp(now + e * 2.5 * sharp, min(lo - 0.04, now), max(hi + 0.04, now));
        rgb += vec3<f32>(to - now);
    }
    return clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    var c = textureSample(tex, samp, in.uv);
    let dims = vec2<f32>(textureDimensions(tex, 0));
    let scale = max(length(dpdx(in.uv) * dims), length(dpdy(in.uv) * dims));
    let flags = u32(d.misc.z + 0.5);
    if ((flags & 1u) != 0u) {
        c.a = 1.0;
    }
    var rgb = c.rgb;
    if ((flags & 32u) != 0u) {
        rgb = detail(rgb, in.uv, scale);
    }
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
