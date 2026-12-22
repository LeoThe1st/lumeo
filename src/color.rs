//! Colour management. Images keep their pixels in the colour space they were
//! saved in, so edits and saving never lose colour. When an image is drawn its
//! colours are converted to the monitor's with a 3D lookup table on the GPU.

use moxcms::{ColorProfile, DataColorSpace, Layout, ProfileText, RenderingIntent, TransferCharacteristics, TransformOptions};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// An RGB colour profile. No profile at all means sRGB.
pub struct Profile {
    /// Hash of the ICC data: equal profiles have equal ids.
    pub id: u64,
    pub name: String,
    inner: ColorProfile,
}

impl std::fmt::Debug for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Profile({})", self.name)
    }
}

/// Points per axis of the lookup table.
pub const CUBE: usize = 65;

/// Differences below one and a half 8-bit steps are rounding, not colour.
const IDENTITY_EPS: f32 = 1.5 / 255.0;

impl Profile {
    /// Parse an ICC profile. `None` when it can't be used for RGB pixels:
    /// broken data, CMYK or grey profiles (such images are decoded to RGB
    /// already) and HDR curves, which need tone mapping instead.
    pub fn from_icc(data: &[u8]) -> Option<Arc<Profile>> {
        let inner = match ColorProfile::new_from_slice(data) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("ICC profile ignored: {e:?}");
                return None;
            }
        };
        if inner.color_space != DataColorSpace::Rgb {
            return None;
        }
        if inner
            .cicp
            .as_ref()
            .is_some_and(|c| matches!(c.transfer_characteristics, TransferCharacteristics::Smpte2084 | TransferCharacteristics::Hlg))
        {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        data.hash(&mut h);
        Some(Arc::new(Profile { id: h.finish(), name: profile_name(&inner), inner }))
    }

    pub fn adobe_rgb() -> Arc<Profile> {
        Arc::new(Profile { id: 1, name: "Adobe RGB (1998)".into(), inner: ColorProfile::new_adobe_rgb() })
    }
}

fn profile_name(p: &ColorProfile) -> String {
    let s = match &p.description {
        Some(ProfileText::PlainString(s)) => s.clone(),
        Some(ProfileText::Localizable(v)) => {
            v.iter().find(|l| l.language == "en").or(v.first()).map(|l| l.value.clone()).unwrap_or_default()
        }
        Some(ProfileText::Description(d)) => d.ascii_string.clone(),
        None => String::new(),
    };
    let s = s.trim_matches(|c: char| c.is_control() || c.is_whitespace()).to_string();
    if s.is_empty() { "ICC".into() } else { s }
}

/// Colour space of a decoded image: its ICC profile, or Adobe RGB when a
/// camera only says so in EXIF. `None` = sRGB or unknown.
pub fn image_profile(icc: Option<&[u8]>, exif: Option<&[u8]>) -> Option<Arc<Profile>> {
    if let Some(icc) = icc {
        return Profile::from_icc(icc);
    }
    exif.is_some_and(exif_says_adobe_rgb).then(Profile::adobe_rgb)
}

/// DCF cameras mark Adobe RGB files with the interoperability index "R03".
fn exif_says_adobe_rgb(raw: &[u8]) -> bool {
    let raw = raw.strip_prefix(b"Exif\0\0").unwrap_or(raw);
    let Ok(ex) = exif::Reader::new().read_raw(raw.to_vec()) else { return false };
    let r03 = ex
        .get_field(exif::Tag::InteroperabilityIndex, exif::In::PRIMARY)
        .is_some_and(|f| matches!(&f.value, exif::Value::Ascii(v) if v.first().is_some_and(|s| s.starts_with(b"R03"))));
    // 2 isn't in the EXIF standard, but some software writes it
    let cs2 = ex.get_field(exif::Tag::ColorSpace, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)) == Some(2);
    r03 || cs2
}

fn options() -> TransformOptions {
    TransformOptions { rendering_intent: RenderingIntent::RelativeColorimetric, ..Default::default() }
}

/// Lookup table from `src` to `dst` (`None` = sRGB): `CUBE`³ RGB points, red
/// fastest. `None` when the conversion would change nothing visible.
pub fn build_cube(src: Option<&Profile>, dst: Option<&Profile>) -> Option<Vec<[f32; 3]>> {
    if src.map(|p| p.id) == dst.map(|p| p.id) {
        return None;
    }
    let srgb = ColorProfile::new_srgb();
    let (s, d) = (src.map_or(&srgb, |p| &p.inner), dst.map_or(&srgb, |p| &p.inner));
    let tf = match s.create_transform_f32(Layout::Rgb, d, Layout::Rgb, options()) {
        Ok(t) => t,
        Err(e) => {
            log::warn!("colour conversion {src:?} -> {dst:?}: {e:?}");
            return None;
        }
    };
    let n = CUBE;
    let k = 1.0 / (n - 1) as f32;
    let mut input = Vec::with_capacity(n * n * n * 3);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                input.extend_from_slice(&[r as f32 * k, g as f32 * k, b as f32 * k]);
            }
        }
    }
    let mut out = vec![0f32; input.len()];
    if let Err(e) = tf.transform(&input, &mut out) {
        log::warn!("colour conversion {src:?} -> {dst:?}: {e:?}");
        return None;
    }
    for v in &mut out {
        *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    }
    if input.iter().zip(&out).all(|(a, b)| (a - b).abs() < IDENTITY_EPS) {
        return None;
    }
    Some(out.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

/// Convert RGBA8 pixels to sRGB, for the clipboard, thumbnails and file
/// formats that can't carry a profile.
pub fn to_srgb(p: &Profile, rgba: &mut [u8]) {
    let srgb = ColorProfile::new_srgb();
    match p.inner.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, options()) {
        Ok(t) => convert(rgba, |a, b| t.transform(a, b).is_ok()),
        Err(e) => log::warn!("convert {p:?} to sRGB: {e:?}"),
    }
}

/// The same for 16 bits per channel.
pub fn to_srgb16(p: &Profile, rgba: &mut [u16]) {
    let srgb = ColorProfile::new_srgb();
    match p.inner.create_transform_16bit(Layout::Rgba, &srgb, Layout::Rgba, options()) {
        Ok(t) => convert(rgba, |a, b| t.transform(a, b).is_ok()),
        Err(e) => log::warn!("convert {p:?} to sRGB: {e:?}"),
    }
}

fn convert<T: Copy + Default>(px: &mut [T], transform: impl Fn(&[T], &mut [T]) -> bool) {
    let mut row = vec![T::default(); 4096 * 4];
    for chunk in px.chunks_mut(4096 * 4) {
        let out = &mut row[..chunk.len()];
        if transform(chunk, out) {
            chunk.copy_from_slice(out);
        }
    }
}

/// IEEE half float bits of a value in 0..=1.
pub fn half(v: f32) -> u16 {
    let bits = v.clamp(0.0, 1.0).to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exp <= 0 {
        // too small for a normal half: below 1/16384, round to a subnormal
        return (v.clamp(0.0, 1.0) * 16_777_216.0).round() as u16;
    }
    // a carry out of the mantissa correctly bumps the exponent
    (((exp as u32) << 10 | (bits & 0x7f_ffff) >> 13) + ((bits >> 12) & 1)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(p: ColorProfile) -> Arc<Profile> {
        Profile::from_icc(&p.encode().unwrap()).unwrap()
    }

    /// What the GPU does with the table.
    fn sample(cube: &[[f32; 3]], c: [f32; 3]) -> [f32; 3] {
        let m = (CUBE - 1) as f32;
        let mut out = [0.0; 3];
        for corner in 0..8 {
            let mut w = 1.0;
            let mut ix = [0usize; 3];
            for a in 0..3 {
                let x = c[a] * m;
                let i = (x.floor() as usize).min(CUBE - 2);
                let f = x - i as f32;
                let hi = corner >> a & 1;
                ix[a] = i + hi;
                w *= if hi == 1 { f } else { 1.0 - f };
            }
            let p = cube[ix[0] + CUBE * (ix[1] + CUBE * ix[2])];
            for a in 0..3 {
                out[a] += p[a] * w;
            }
        }
        out
    }

    #[test]
    fn srgb_needs_no_conversion() {
        assert!(build_cube(None, None).is_none());
        let p = profile(ColorProfile::new_srgb());
        assert!(build_cube(Some(&p), None).is_none());
        assert!(build_cube(None, Some(&p)).is_none());
    }

    #[test]
    fn known_colours() {
        // Adobe RGB (0, 255, 0) is outside sRGB; a muted green isn't.
        let mut px = [120u8, 160, 110, 77, 128, 128, 128, 255];
        to_srgb(&Profile::adobe_rgb(), &mut px);
        // reference: standard Adobe RGB -> XYZ -> sRGB matrices
        assert_eq!(px[3], 77, "alpha is kept");
        assert!(px[0].abs_diff(98) <= 1 && px[1].abs_diff(161) <= 1 && px[2].abs_diff(108) <= 1, "{px:?}");
        assert!(px[4..7].iter().all(|v| v.abs_diff(128) <= 2), "grey stays grey: {px:?}");
    }

    #[test]
    fn cube_matches_direct_conversion() {
        let srgb = ColorProfile::new_srgb();
        for (name, p, limit) in [
            ("adobe", ColorProfile::new_adobe_rgb(), 4.0),
            ("p3", ColorProfile::new_display_p3(), 4.0),
            ("prophoto", ColorProfile::new_pro_photo_rgb(), 12.0),
        ] {
            let src = profile(p);
            for (s, d) in [(Some(&*src), None), (None, Some(&*src))] {
                let t0 = std::time::Instant::now();
                let cube = build_cube(s, d).unwrap();
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                let tf = s
                    .map_or(&srgb, |p| &p.inner)
                    .create_transform_f32(Layout::Rgb, d.map_or(&srgb, |p| &p.inner), Layout::Rgb, options())
                    .unwrap();
                let (mut worst, mut sum, mut n) = (0f32, 0f32, 0);
                for r in (0..=255).step_by(15) {
                    for g in (0..=255).step_by(15) {
                        for b in (0..=255).step_by(15) {
                            let c = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
                            let mut want = [0f32; 3];
                            tf.transform(&c, &mut want).unwrap();
                            let got = sample(&cube, c);
                            for a in 0..3 {
                                let e = (got[a] - want[a].clamp(0.0, 1.0)).abs() * 255.0;
                                // clipping puts a kink in the table; judge colours that fit
                                if want.iter().all(|v| (0.1..=0.95).contains(v)) {
                                    worst = worst.max(e);
                                }
                                sum += e;
                                n += 1;
                            }
                        }
                    }
                }
                let mean = sum / n as f32;
                println!("{name} {:?}->{:?}: mean {mean:.3}, worst {worst:.2} (8-bit steps), {ms:.1} ms", s.is_some(), d.is_some());
                assert!(mean < 0.35, "{name}: mean error {mean}");
                assert!(worst < limit, "{name}: worst in-gamut error {worst}");
            }
        }
    }

    #[test]
    fn unusable_profiles_are_ignored() {
        assert!(Profile::from_icc(b"not a profile").is_none());
        assert!(Profile::from_icc(&ColorProfile::new_gray_with_gamma(2.2).encode().unwrap()).is_none());
        assert!(image_profile(None, None).is_none());
    }

    #[test]
    fn half_floats() {
        assert_eq!(half(0.0), 0);
        assert_eq!(half(1.0), 0x3c00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(0.99999), 0x3c00);
        assert_eq!(half(1.0 / 16_777_216.0), 1);
    }
}
