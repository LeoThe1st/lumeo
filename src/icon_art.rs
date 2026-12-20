// Procedural app icon, shared by build.rs (to make the .ico) and the app
// (window icon). Returns straight-alpha RGBA.

#[allow(dead_code)]
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    let rad = s * 0.22;
    let inset = s * 0.04;
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0f32; 4];
            // 4x4 supersampling
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                    // rounded square
                    let hx = (px - s / 2.0).abs() - (s / 2.0 - inset - rad);
                    let hy = (py - s / 2.0).abs() - (s / 2.0 - inset - rad);
                    let d = (hx.max(0.0).powi(2) + hy.max(0.0).powi(2)).sqrt() + hx.max(hy).min(0.0) - rad;
                    if d > 0.0 {
                        continue;
                    }
                    // vertical gradient: violet -> blue
                    let t = py / s;
                    let mut c = [0.48 + (0.20 - 0.48) * t, 0.36 + (0.52 - 0.36) * t, 0.98 + (1.0 - 0.98) * t];
                    let u = px / s;
                    let v = py / s;
                    // sun
                    let sd = ((u - 0.68).powi(2) + (v - 0.32).powi(2)).sqrt();
                    if sd < 0.095 {
                        c = [1.0, 0.86, 0.45];
                    }
                    // mountains
                    let m1 = 0.78 - (0.5 - (u - 0.36).abs()) * 0.95;
                    let m2 = 0.80 - (0.42 - (u - 0.70).abs()) * 0.75;
                    if v > m1.max(0.30) && v < 0.82 && u > 0.12 && u < 0.88 {
                        c = [0.97, 0.97, 1.0];
                    } else if v > m2.max(0.42) && v < 0.82 && u > 0.12 && u < 0.88 {
                        c = [0.82, 0.86, 1.0];
                    }
                    acc[0] += c[0];
                    acc[1] += c[1];
                    acc[2] += c[2];
                    acc[3] += 1.0;
                }
            }
            let i = ((y * size + x) * 4) as usize;
            if acc[3] > 0.0 {
                out[i] = (acc[0] / acc[3] * 255.0) as u8;
                out[i + 1] = (acc[1] / acc[3] * 255.0) as u8;
                out[i + 2] = (acc[2] / acc[3] * 255.0) as u8;
                out[i + 3] = (acc[3] / 16.0 * 255.0) as u8;
            }
        }
    }
    out
}
