//! Brightness histogram of a photo with its current corrections.

use crate::gfx::Adjust;

pub const BINS: usize = 256;

#[derive(Clone)]
pub struct Histogram {
    /// Red, green, blue; heights from 0 to 1.
    pub bins: Box<[[f32; BINS]; 3]>,
    /// Share of pixels with a channel at the very top.
    pub blown: f32,
    /// Share of pixels that are fully black.
    pub crushed: f32,
}

pub fn compute(samples: &[[u16; 3]], adjust: &Adjust, curve: &[(f32, f32)]) -> Histogram {
    let lut = (!crate::edit::curve_is_identity(curve)).then(|| crate::edit::curve_lut(curve));
    let plain = adjust.is_identity() && lut.is_none();
    let mut count = [[0u32; BINS]; 3];
    let (mut blown, mut crushed) = (0u32, 0u32);
    for s in samples {
        let mut c = s.map(|v| v as f32 / 65535.0);
        if !plain {
            c = crate::edit::correct(c, adjust, lut.as_ref());
        }
        let b = c.map(|v| (v * 255.0 + 0.5) as usize);
        for k in 0..3 {
            count[k][b[k].min(BINS - 1)] += 1;
        }
        blown += (b[0].max(b[1]).max(b[2]) >= BINS - 1) as u32;
        crushed += (b[0].max(b[1]).max(b[2]) == 0) as u32;
    }
    // Clipped pixels pile up in the end bins; scale by the rest, or one white
    // sky flattens everything else. A few lone spikes may go over the top.
    let mut inner: Vec<u32> = count.iter().flat_map(|c| c[1..BINS - 1].iter().copied()).collect();
    inner.sort_unstable();
    let top = inner[inner.len() * 995 / 1000].max(1) as f32 * 1.1;
    let mut bins = Box::new([[0f32; BINS]; 3]);
    for k in 0..3 {
        for i in 0..BINS {
            bins[k][i] = (count[k][i] as f32 / top).min(1.0);
        }
    }
    let n = samples.len().max(1) as f32;
    Histogram { bins, blown: blown as f32 / n, crushed: crushed as f32 / n }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_clipping_after_correction() {
        // a quarter black, a quarter white, the rest mid grey
        let s: Vec<[u16; 3]> = (0..4000).map(|i| [[0u16, 65535, 30000, 30000][i % 4]; 3]).collect();
        let id = crate::edit::IDENTITY_CURVE;
        let h = compute(&s, &Adjust::default(), &id);
        assert_eq!((h.blown, h.crushed), (0.25, 0.25));
        let h = compute(&s, &Adjust { exposure: 3.0, ..Default::default() }, &id);
        assert_eq!((h.blown, h.crushed), (0.75, 0.25));
        compute(&[], &Adjust::default(), &id);
    }
}
