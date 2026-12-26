//! Corrections of RAW files. The file itself is never changed: crop, turns,
//! tone and colour are kept as text in its `.xmp` and applied when it is shown
//! or exported.

use super::marks;
use super::{MediaKind, kind_of};
use crate::edit::{EditOp, IDENTITY_CURVE, curve_is_identity};
use crate::gfx::Adjust;
use std::path::Path;

pub type Curve = Vec<(f32, f32)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Size of the picture that crops are measured in.
    pub size: Option<(u32, u32)>,
    /// Crop, turns and resizing, in order.
    pub ops: Vec<EditOp>,
    pub adjust: Adjust,
    pub curve: Curve,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { size: None, ops: Vec::new(), adjust: Adjust::default(), curve: IDENTITY_CURVE.to_vec() }
    }
}

type Field = (&'static str, f32, f32, fn(&mut Adjust) -> &mut f32);
const FIELDS: [Field; 10] = [
    ("exposure", -10.0, 10.0, |a| &mut a.exposure),
    ("contrast", -1.0, 1.0, |a| &mut a.contrast),
    ("saturation", -1.0, 1.0, |a| &mut a.saturation),
    ("gamma", 0.1, 10.0, |a| &mut a.gamma),
    ("temperature", -1.0, 1.0, |a| &mut a.temperature),
    ("tint", -1.0, 1.0, |a| &mut a.tint),
    ("highlights", -1.0, 1.0, |a| &mut a.highlights),
    ("shadows", -1.0, 1.0, |a| &mut a.shadows),
    ("sharpness", 0.0, 1.0, |a| &mut a.sharpness),
    ("noise", 0.0, 1.0, |a| &mut a.noise),
];

/// Resizing to more than this is taken for a damaged file.
const MAX_PIXELS: u64 = 400_000_000;

impl Settings {
    pub fn has_colour(&self) -> bool {
        !self.adjust.is_identity() || !curve_is_identity(&self.curve)
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && !self.has_colour()
    }

    /// `1 size=6048x4024 rotate=1 crop=10,20,3000,2000 exposure=0.5`
    pub fn to_text(&self) -> String {
        let mut v = vec!["1".to_string()];
        if let Some((w, h)) = self.size.filter(|_| !self.ops.is_empty()) {
            v.push(format!("size={w}x{h}"));
        }
        for op in &self.ops {
            v.push(match op {
                EditOp::Rotate(d) => format!("rotate={d}"),
                EditOp::FlipH => "fliph".into(),
                EditOp::FlipV => "flipv".into(),
                EditOp::Crop { x, y, w, h } => format!("crop={x},{y},{w},{h}"),
                EditOp::Resize { w, h } => format!("resize={w}x{h}"),
                EditOp::FreeRotate(d) => format!("turn={d}"),
                EditOp::Straighten(d) => format!("level={d}"),
                EditOp::Adjust(..) => continue,
            });
        }
        let (mut a, mut plain) = (self.adjust, Adjust::default());
        for (name, _, _, get) in FIELDS {
            if get(&mut a) != get(&mut plain) {
                v.push(format!("{name}={}", get(&mut a)));
            }
        }
        if !curve_is_identity(&self.curve) {
            let points: Vec<String> = self.curve.iter().map(|p| format!("{},{}", p.0, p.1)).collect();
            v.push(format!("curve={}", points.join(",")));
        }
        v.join(" ")
    }

    /// `None` for what a later version wrote.
    pub fn parse(text: &str) -> Option<Settings> {
        let mut words = text.split_whitespace();
        if words.next() != Some("1") {
            return None;
        }
        let ints = |v: &str| v.split([',', 'x']).map(|n| n.parse::<u32>().ok()).collect::<Option<Vec<u32>>>();
        let floats = |v: &str| v.split(',').map(|n| n.parse::<f32>().ok().filter(|n| n.is_finite())).collect::<Option<Vec<f32>>>();
        let mut out = Settings::default();
        for word in words.take(300) {
            let (name, v) = word.split_once('=').unwrap_or((word, ""));
            let (i, f) = (ints(v).unwrap_or_default(), floats(v).unwrap_or_default());
            match (name, &i[..], &f[..]) {
                ("size", &[w, h], _) if w > 0 && h > 0 => out.size = Some((w, h)),
                ("rotate", _, &[d]) => out.ops.push(EditOp::Rotate(d as i32)),
                ("fliph", ..) => out.ops.push(EditOp::FlipH),
                ("flipv", ..) => out.ops.push(EditOp::FlipV),
                ("crop", &[x, y, w, h], _) if w > 0 && h > 0 => out.ops.push(EditOp::Crop { x, y, w, h }),
                ("resize", &[w, h], _) if w > 0 && h > 0 && w as u64 * h as u64 <= MAX_PIXELS => out.ops.push(EditOp::Resize { w, h }),
                ("turn", _, &[d]) => out.ops.push(EditOp::FreeRotate(d % 360.0)),
                ("level", _, &[d]) => out.ops.push(EditOp::Straighten(d.clamp(-crate::edit::LEVEL_MAX, crate::edit::LEVEL_MAX))),
                ("curve", _, p) if p.len() >= 4 && p.len() % 2 == 0 && p.len() <= 128 => {
                    out.curve = p.chunks(2).map(|p| (p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0))).collect();
                }
                (_, _, &[v]) => {
                    if let Some((_, lo, hi, get)) = FIELDS.iter().find(|x| x.0 == name) {
                        *get(&mut out.adjust) = v.clamp(*lo, *hi);
                    }
                }
                _ => log::warn!("unknown correction: {word}"),
            }
        }
        Some(out)
    }

    /// Crop and turns for a picture of this size: the embedded preview of a
    /// RAW file is often smaller than the picture itself.
    pub fn ops_for(&self, size: (u32, u32)) -> Vec<EditOp> {
        scaled(&self.ops, self.size.unwrap_or(size), size, true)
    }
}

/// Operations made on a picture of size `from`, for the same picture in size
/// `to`. Without `resize` the result keeps the scale of `to`.
pub fn scaled(ops: &[EditOp], from: (u32, u32), to: (u32, u32), resize: bool) -> Vec<EditOp> {
    let (mut a, mut b) = (from, to);
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        let new = match *op {
            EditOp::Crop { x, y, w, h } if a != b => {
                let fx = b.0 as f64 / a.0.max(1) as f64;
                let fy = b.1 as f64 / a.1.max(1) as f64;
                let f = |v: u32, k: f64| (v as f64 * k).round() as u32;
                EditOp::Crop { x: f(x, fx), y: f(y, fy), w: f(w, fx).max(1), h: f(h, fy).max(1) }
            }
            EditOp::Resize { w, h } if !resize => {
                a = (w, h);
                continue;
            }
            _ => op.clone(),
        };
        a = crate::edit::size_after(a.0, a.1, std::slice::from_ref(op));
        b = crate::edit::size_after(b.0, b.1, std::slice::from_ref(&new));
        out.push(new);
    }
    out
}

pub fn supported(path: &Path) -> bool {
    kind_of(path) == Some(MediaKind::Raw)
}

/// The corrections of a RAW file; `None` for other files.
pub fn read(path: &Path) -> Option<Settings> {
    if !supported(path) {
        return None;
    }
    Settings::parse(&marks::current_edits(path)?).filter(|s| !s.is_empty())
}

/// Have the corrections written in the background, see [`marks::flush`].
pub fn enqueue(path: &Path, s: &Settings) {
    marks::enqueue_edits(path, (!s.is_empty()).then(|| s.to_text()));
}

/// A small picture of a RAW file the way it is shown.
pub fn on_thumbnail(path: &Path, (w, h, px): (u32, u32, Vec<u8>)) -> (u32, u32, Vec<u8>) {
    use super::decode::{Decoded, Frame, ImageInfo, Pixels};
    let Some(s) = read(path).filter(|_| w > 0 && h > 0) else { return (w, h, px) };
    let ops = scaled(&s.ops, s.size.unwrap_or((w, h)), (w, h), false);
    let d = Decoded::new(w, h, vec![Frame { px: Pixels::U8(px.into()), delay_ms: 0 }], ImageInfo::default(), false);
    let d = if ops.is_empty() { Ok(d) } else { crate::edit::apply_ops(&d, &ops) };
    match d {
        Ok(d) => (d.width, d.height, std::sync::Arc::unwrap_or_clone(crate::edit::corrected(&d.frames[0].px, d.width, &s.adjust.without_detail(), &s.curve).rgba8())),
        Err(_) => (0, 0, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_there_and_back() {
        let s = Settings {
            size: Some((6048, 4024)),
            ops: vec![EditOp::Rotate(-1), EditOp::Crop { x: 10, y: 20, w: 3000, h: 2000 }, EditOp::FlipH, EditOp::FlipV, EditOp::FreeRotate(-2.35), EditOp::Straighten(1.4), EditOp::Resize { w: 1920, h: 1280 }],
            adjust: Adjust { exposure: 0.1, gamma: 1.25, sharpness: 0.4, noise: 0.25, shadows: -0.333_333_34, ..Default::default() },
            curve: vec![(0.0, 0.05), (0.4, 0.55), (1.0, 1.0)],
        };
        assert_eq!(Settings::parse(&s.to_text()), Some(s.clone()));
        assert!(!s.to_text().contains(['<', '&', '"']));
        assert_eq!(Settings::default().to_text(), "1");
        assert!(Settings::parse("1").unwrap().is_empty());
        let only = Settings { adjust: s.adjust, ..Default::default() };
        assert_eq!(Settings::parse(&only.to_text()), Some(only));
    }

    #[test]
    fn damaged_text_does_no_harm() {
        assert_eq!(Settings::parse("2 exposure=1"), None);
        assert_eq!(Settings::parse(""), None);
        for bad in ["crop=1,2,3", "crop=1,2,0,4", "resize=99999x99999", "exposure=NaN", "exposure=", "curve=0,1", "curve=0,inf,1,1", "size=0x5", "what=1", "rotate"] {
            assert!(Settings::parse(&format!("1 {bad}")).unwrap().is_empty(), "{bad}");
        }
        assert_eq!(Settings::parse("1 exposure=500 what").unwrap().adjust.exposure, 10.0);
    }

    #[test]
    fn crops_follow_the_size() {
        let ops = vec![EditOp::Rotate(1), EditOp::Crop { x: 400, y: 600, w: 2000, h: 1000 }, EditOp::Crop { x: 100, y: 100, w: 200, h: 200 }];
        // the preview is half as large, and turned the same way
        let half = scaled(&ops, (6000, 4000), (3000, 2000), true);
        assert_eq!(half[1], EditOp::Crop { x: 200, y: 300, w: 1000, h: 500 });
        assert_eq!(half[2], EditOp::Crop { x: 50, y: 50, w: 100, h: 100 });
        assert_eq!(scaled(&half, (3000, 2000), (6000, 4000), true), ops);
        // after a resize the sizes are the same, unless it is left out
        let ops = vec![EditOp::Resize { w: 600, h: 400 }, EditOp::Crop { x: 60, y: 40, w: 300, h: 200 }];
        assert_eq!(scaled(&ops, (6000, 4000), (3000, 2000), true), ops);
        assert_eq!(scaled(&ops, (6000, 4000), (300, 200), false), [EditOp::Crop { x: 30, y: 20, w: 150, h: 100 }]);
    }
}
