// Instanced SDF shapes: rounded rects (with border / soft shadow), line segments,
// triangles, rings/arcs and checkerboards. Output is premultiplied alpha.

struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

struct VIn {
    @builtin(vertex_index) vi: u32,
    @location(0) bounds: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) color2: vec4<f32>,
    @location(3) a: vec4<f32>,
    @location(4) b: vec4<f32>,
    @location(5) params: vec4<f32>,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) p: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) color2: vec4<f32>,
    @location(3) a: vec4<f32>,
    @location(4) b: vec4<f32>,
    @location(5) params: vec4<f32>,
};

@vertex
fn vs_main(in: VIn) -> VOut {
    var out: VOut;
    let corner = vec2<f32>(f32(in.vi & 1u), f32((in.vi >> 1u) & 1u));
    let p = mix(in.bounds.xy, in.bounds.zw, corner);
    out.pos = vec4<f32>(p / g.screen * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.p = p;
    out.color = in.color;
    out.color2 = in.color2;
    out.a = in.a;
    out.b = in.b;
    out.params = in.params;
    return out;
}

fn sd_round_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(half.x, half.y));
    let q = abs(p) - half + vec2<f32>(rr);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn sd_triangle(p: vec2<f32>, p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>) -> f32 {
    let e0 = p1 - p0;
    let e1 = p2 - p1;
    let e2 = p0 - p2;
    let v0 = p - p0;
    let v1 = p - p1;
    let v2 = p - p2;
    let pq0 = v0 - e0 * clamp(dot(v0, e0) / dot(e0, e0), 0.0, 1.0);
    let pq1 = v1 - e1 * clamp(dot(v1, e1) / dot(e1, e1), 0.0, 1.0);
    let pq2 = v2 - e2 * clamp(dot(v2, e2) / dot(e2, e2), 0.0, 1.0);
    let s = sign(e0.x * e2.y - e0.y * e2.x);
    let d = min(min(vec2<f32>(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x)),
                    vec2<f32>(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x))),
                    vec2<f32>(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x)));
    return -sqrt(d.x) * sign(d.y);
}

fn premul(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb * c.a, c.a);
}

const PI: f32 = 3.14159265;

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let kind = i32(in.params.x + 0.5);
    let p = in.p;
    if (kind == 0) {
        // rounded rect: a = rect, params.y = radius, params.z = border width, params.w = softness
        let c = (in.a.xy + in.a.zw) * 0.5;
        let half = (in.a.zw - in.a.xy) * 0.5;
        let d = sd_round_box(p - c, half, in.params.y);
        let soft = max(in.params.w, 1.0);
        var cov: f32;
        if (soft > 1.0) {
            cov = 1.0 - smoothstep(-soft * 0.5, soft * 0.5, d);
        } else {
            cov = clamp(0.5 - d, 0.0, 1.0);
        }
        let bw = in.params.z;
        var col = premul(in.color);
        if (bw > 0.0) {
            let t = clamp(d + bw + 0.5, 0.0, 1.0);
            col = mix(col, premul(in.color2), t);
        }
        return col * cov;
    } else if (kind == 1) {
        // segment: a.xy -> a.zw, params.y = thickness
        let d = sd_segment(p, in.a.xy, in.a.zw) - in.params.y * 0.5;
        let cov = clamp(0.5 - d, 0.0, 1.0);
        return premul(in.color) * cov;
    } else if (kind == 2) {
        let d = sd_triangle(p, in.a.xy, in.a.zw, in.b.xy);
        let cov = clamp(0.5 - d, 0.0, 1.0);
        return premul(in.color) * cov;
    } else if (kind == 3) {
        // ring / arc: center a.xy, radius a.z, thickness params.y, b.x start angle, b.y sweep
        let v = p - in.a.xy;
        var d = abs(length(v) - in.a.z) - in.params.y * 0.5;
        let sweep = in.b.y;
        if (sweep < 2.0 * PI - 0.001) {
            var ang = atan2(v.y, v.x) - in.b.x;
            ang = ang - floor(ang / (2.0 * PI)) * 2.0 * PI;
            if (ang > sweep) {
                // distance to the arc end caps
                let a0 = vec2<f32>(cos(in.b.x), sin(in.b.x)) * in.a.z + in.a.xy;
                let a1 = vec2<f32>(cos(in.b.x + sweep), sin(in.b.x + sweep)) * in.a.z + in.a.xy;
                d = min(length(p - a0), length(p - a1)) - in.params.y * 0.5;
            }
        }
        let cov = clamp(0.5 - d, 0.0, 1.0);
        return premul(in.color) * cov;
    } else if (kind == 4) {
        // checkerboard inside rect a, cell size params.y, radius params.z
        let c = (in.a.xy + in.a.zw) * 0.5;
        let half = (in.a.zw - in.a.xy) * 0.5;
        let d = sd_round_box(p - c, half, in.params.z);
        let cov = clamp(0.5 - d, 0.0, 1.0);
        let cell = floor((p - in.a.xy) / max(in.params.y, 1.0));
        let odd = (i32(cell.x) + i32(cell.y)) & 1;
        var col = in.color;
        if (odd == 1) {
            col = in.color2;
        }
        return premul(col) * cov;
    }
    // filled circle: center a.xy radius a.z
    let d = length(p - in.a.xy) - in.a.z;
    let cov = clamp(0.5 - d, 0.0, 1.0);
    return premul(in.color) * cov;
}
