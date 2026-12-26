//! Sharpening and noise reduction for saved pictures. `detail()` in image.wgsl
//! does the same on screen.
//!
//! Every pixel becomes an average of its 7×7 surroundings, where pixels that
//! differ too much don't count: edges stay. Colour is smoothed more than
//! brightness, since coloured specks are what bothers most. Sharpening adds
//! what a pixel's brightness has over its blurred surroundings.

use crate::edit::Channel;

/// Rows and columns looked at on each side.
const R: usize = 3;
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The weight of a pixel at this distance in the average.
fn near(dx: i32, dy: i32) -> f32 {
    (-((dx * dx + dy * dy) as f32) / 6.5).exp()
}

/// For the blur that sharpening compares with (5×5).
fn blur(dx: i32, dy: i32) -> f32 {
    if dx.abs() > 2 || dy.abs() > 2 { 0.0 } else { (-((dx * dx + dy * dy) as f32) / 2.0).exp() }
}

/// 3×3, sums up to 1.
fn close(dx: i32, dy: i32) -> f32 {
    if dx.abs() > 1 || dy.abs() > 1 { 0.0 } else { [0.25, 0.125, 0.0625][(dx.abs() + dy.abs()) as usize] }
}

/// `sharpness` and `noise` are 0..=1. The picture is `w` pixels wide, RGBA.
pub fn apply<T: Channel>(src: &[T], w: usize, sharpness: f32, noise: f32) -> Vec<T> {
    let mut out = src.to_vec();
    if w == 0 || src.len() < w * 4 || (sharpness <= 0.0 && noise <= 0.0) {
        return out;
    }
    let h = src.len() / (w * 4);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    // small parts, so that slow cores don't hold up the others
    let rows = h.div_ceil(threads * 4).max(16);
    let parts = std::sync::Mutex::new(out.chunks_mut(rows * w * 4).enumerate());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some((i, part)) = parts.lock().unwrap().next() else { return };
                    strip(src, w, h, i * rows, part, sharpness, noise);
                }
            });
        }
    });
    out
}

/// Colour planes of some rows, each with `R` more pixels on both sides.
struct Planes {
    stride: usize,
    /// red, green, blue, alpha, brightness
    p: [Vec<f32>; 5],
}

fn planes<T: Channel>(src: &[T], w: usize, h: usize, y0: usize, rows: usize) -> Planes {
    let stride = w + 2 * R;
    let mut p: [Vec<f32>; 5] = std::array::from_fn(|_| vec![0.0; stride * (rows + 2 * R)]);
    for r in 0..rows + 2 * R {
        let y = (y0 + r).saturating_sub(R).min(h - 1);
        let line = &src[y * w * 4..][..w * 4];
        for x in 0..stride {
            let px = &line[x.saturating_sub(R).min(w - 1) * 4..][..4];
            let i = r * stride + x;
            for k in 0..4 {
                p[k][i] = px[k].to_unit();
            }
            p[4][i] = LUMA[0] * p[0][i] + LUMA[1] * p[1][i] + LUMA[2] * p[2][i];
        }
    }
    Planes { stride, p }
}

/// 1 at no difference, 0 from `1 / k` on (`k` is one over the largest square).
#[inline(always)]
fn alike(d2: f32, k: f32) -> f32 {
    let t = (1.0 - d2 * k).max(0.0);
    t * t
}

fn strip<T: Channel>(src: &[T], w: usize, h: usize, y0: usize, out: &mut [T], sharpness: f32, noise: f32) {
    let rows = out.len() / (w * 4);
    let Planes { stride, p } = planes(src, w, h, y0, rows);
    let r = R as i32;
    let (rl, rc) = ranges(noise);
    let (kl, kl2, kc) = (1.0 / (rl * rl), 1.0 / (4.0 * rl * rl), 1.0 / (rc * rc));
    let mix = (noise * 4.0).min(1.0);
    let line = || vec![0f32; w];
    let mut about: [Vec<f32>; 3] = std::array::from_fn(|_| line());
    let (mut wl, mut sl, mut wc, mut soft, mut lo, mut hi) = (line(), line(), line(), line(), line(), line());
    let mut sc: [Vec<f32>; 3] = std::array::from_fn(|_| line());
    let blur_sum: f32 = (-r..=r).flat_map(|dy| (-r..=r).map(move |dx| blur(dx, dy))).sum();
    for y in 0..rows {
        // the row `dy` below, moved by `dx`
        let row = |k: usize, dx: i32, dy: i32| {
            let at = (y as i32 + r + dy) as usize * stride + (r + dx) as usize;
            &p[k][at..at + w]
        };
        let around = (-r..=r).flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)));
        if noise > 0.0 {
            // what the others are compared with: a single wrong pixel must not
            // speak for itself
            for k in 0..3 {
                for (a, c) in about[k].iter_mut().zip(row(k, 0, 0)) {
                    *a = c * 0.5;
                }
                for (dx, dy) in around.clone().filter(|(dx, dy)| close(*dx, *dy) > 0.0) {
                    let g = close(dx, dy) * 0.5;
                    for (a, c) in about[k].iter_mut().zip(row(k, dx, dy)) {
                        *a += c * g;
                    }
                }
            }
            for v in [&mut wl, &mut sl, &mut wc].into_iter().chain(&mut sc) {
                v.fill(0.0);
            }
            for (dx, dy) in around.clone() {
                let g = near(dx, dy);
                let (cr, cg, cb, ca, cl) = (row(0, dx, dy), row(1, dx, dy), row(2, dx, dy), row(3, dx, dy), row(4, dx, dy));
                let (ar, ag, ab) = (&about[0][..w], &about[1][..w], &about[2][..w]);
                let (wl, sl, wc) = (&mut wl[..w], &mut sl[..w], &mut wc[..w]);
                let [s0, s1, s2] = &mut sc;
                let (s0, s1, s2) = (&mut s0[..w], &mut s1[..w], &mut s2[..w]);
                for x in 0..w {
                    let (dr, dg, db) = (cr[x] - ar[x], cg[x] - ag[x], cb[x] - ab[x]);
                    let dl = LUMA[0] * dr + LUMA[1] * dg + LUMA[2] * db;
                    let (er, eg, eb) = (dr - dl, dg - dl, db - dl);
                    let same = g * ca[x] * alike(er * er + eg * eg + eb * eb, kc);
                    let a = same * alike(dl * dl, kl);
                    let c = same * alike(dl * dl, kl2);
                    wl[x] += a;
                    sl[x] += a * cl[x];
                    wc[x] += c;
                    s0[x] += c * (cr[x] - cl[x]);
                    s1[x] += c * (cg[x] - cl[x]);
                    s2[x] += c * (cb[x] - cl[x]);
                }
            }
        }
        if sharpness > 0.0 {
            soft.fill(0.0);
            lo.fill(f32::MAX);
            hi.fill(f32::MIN);
            for (dx, dy) in around.clone().filter(|(dx, dy)| blur(*dx, *dy) > 0.0) {
                let g = blur(dx, dy) / blur_sum;
                let inner = close(dx, dy) > 0.0;
                let l = row(4, dx, dy);
                for x in 0..w {
                    soft[x] += l[x] * g;
                }
                if inner {
                    for x in 0..w {
                        lo[x] = lo[x].min(l[x]);
                        hi[x] = hi[x].max(l[x]);
                    }
                }
            }
        }
        let c: [&[f32]; 5] = std::array::from_fn(|k| row(k, 0, 0));
        for (x, px) in out[y * w * 4..][..w * 4].chunks_exact_mut(4).enumerate() {
            let mut v = [c[0][x], c[1][x], c[2][x]];
            let l = c[4][x];
            let mut now = l;
            if noise > 0.0 && wl[x] > 1e-4 && wc[x] > 1e-4 {
                now = l + (sl[x] / wl[x] - l) * mix;
                for k in 0..3 {
                    let colour = v[k] - l;
                    v[k] = now + colour + (sc[k][x] / wc[x] - colour) * mix;
                }
            }
            if sharpness > 0.0 {
                let d = l - soft[x];
                // faint differences are noise when there is noise to remove
                let d = d.signum() * (d.abs() - 0.35 * rl * mix).max(0.0);
                let to = (now + d * 2.5 * sharpness).clamp((lo[x] - 0.04).min(now), (hi[x] + 0.04).max(now));
                for k in &mut v {
                    *k += to - now;
                }
            }
            for k in 0..3 {
                px[k] = T::from_unit(v[k].clamp(0.0, 1.0));
            }
        }
    }
}

/// How much brightness and colour may differ and still be taken for noise.
pub fn ranges(noise: f32) -> (f32, f32) {
    (0.03 + 0.17 * noise, 0.06 + 0.44 * noise)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 96;

    /// A soft gradient with a hard edge in the middle, and noise.
    fn picture(noise: f32) -> Vec<u16> {
        let mut seed = 7u32;
        let mut rnd = || {
            // sum of a few: close to a bell curve, deviation 1
            let mut s = 0.0;
            for _ in 0..12 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                s += (seed >> 8) as f32 / (1 << 24) as f32;
            }
            s - 6.0
        };
        let mut v = Vec::new();
        for y in 0..W {
            for x in 0..W {
                let base = if x < W / 2 { [0.25, 0.3, 0.35] } else { [0.7, 0.6, 0.5] };
                for b in base {
                    v.push(u16::from_unit((b + y as f32 / W as f32 * 0.1 + rnd() * noise).clamp(0.0, 1.0)));
                }
                v.push(u16::MAX);
            }
        }
        v
    }

    fn error(a: &[u16], b: &[u16], keep: impl Fn(usize) -> bool) -> f32 {
        let at = |i: usize| i / 4 % W;
        let d: Vec<f32> = (0..a.len()).filter(|i| i % 4 < 3 && keep(at(*i))).map(|i| (a[i].to_unit() - b[i].to_unit()).powi(2)).collect();
        (d.iter().sum::<f32>() / d.len() as f32).sqrt()
    }

    #[test]
    fn noise_goes_and_edges_stay() {
        let (clean, noisy) = (picture(0.0), picture(0.04));
        let out = apply(&noisy, W, 0.0, 0.5);
        let (before, after) = (error(&noisy, &clean, |_| true), error(&out, &clean, |_| true));
        assert!(after < before * 0.45, "{before} -> {after}");
        let edge = |x: usize| (W / 2 - 1..=W / 2).contains(&x);
        let after = error(&out, &clean, edge);
        assert!(after < before * 0.7, "at the edge {before} -> {after}");
        // nothing happens to a clean picture
        assert!(error(&apply(&clean, W, 0.0, 0.5), &clean, |_| true) < 0.004);
    }

    #[test]
    fn a_little_does_little() {
        let noisy = picture(0.04);
        assert_eq!(apply(&noisy, W, 0.0, 0.0), noisy);
        assert!(error(&apply(&noisy, W, 0.0, 0.01), &noisy, |_| true) < 0.004);
        assert!(error(&apply(&noisy, W, 0.01, 0.0), &noisy, |_| true) < 0.004);
    }

    #[test]
    fn sharpening_makes_edges_steeper() {
        // a soft edge
        let soft: Vec<u16> = (0..W * W)
            .flat_map(|i| {
                let v = u16::from_unit(((i % W) as f32 - 44.0).clamp(0.0, 8.0) / 8.0 * 0.4 + 0.3);
                [v, v, v, 1234]
            })
            .collect();
        let out = apply(&soft, W, 1.0, 0.0);
        let at = |v: &[u16], x: usize| v[(W * 40 + x) * 4].to_unit();
        assert!(at(&out, 45) < at(&soft, 45) - 0.003 && at(&out, 51) > at(&soft, 51) + 0.003);
        // flat parts and transparency are left alone, halos stay small
        assert_eq!((at(&out, 10), at(&out, 90), out[3]), (at(&soft, 10), at(&soft, 90), 1234));
        assert!(out.iter().step_by(4).all(|v| (0.255..0.745).contains(&v.to_unit())));
    }

    #[test]
    fn any_size() {
        for (w, h) in [(1, 1), (2, 5), (7, 3), (300, 2)] {
            let v = vec![100u8; w * h * 4];
            assert_eq!(apply(&v, w, 1.0, 1.0), v);
        }
        assert!(apply::<u8>(&[], 0, 1.0, 1.0).is_empty());
    }
}
