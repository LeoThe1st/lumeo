//! Text shaping/layout cache on top of cosmic-text. UI code asks for a layout
//! (to measure it) and the renderer later draws the cached buffer.

use glyphon::cosmic_text::{Ellipsize, EllipsizeHeightLimit};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

pub type TextKey = u64;

#[derive(Clone, Copy, Debug)]
pub struct TextLayout {
    pub key: TextKey,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub bold: bool,
    pub mono: bool,
    pub max_width: Option<f32>,
    pub wrap: bool,
}

impl TextStyle {
    pub fn new(size: f32) -> Self {
        TextStyle { size, bold: false, mono: false, max_width: None, wrap: false }
    }
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.max_width = Some(w.max(1.0));
        self
    }
    pub fn wrap(mut self, w: f32) -> Self {
        self.max_width = Some(w.max(1.0));
        self.wrap = true;
        self
    }
}

pub struct TextBuffers<'a>(&'a HashMap<TextKey, Entry>);

impl<'a> TextBuffers<'a> {
    pub fn get(&self, key: TextKey) -> Option<&'a Buffer> {
        self.0.get(&key).map(|e| &e.buffer)
    }
}

pub struct Entry {
    buffer: Buffer,
    w: f32,
    h: f32,
    last_frame: u64,
}

pub struct TextSystem {
    pub font_system: FontSystem,
    pub swash: SwashCache,
    cache: HashMap<TextKey, Entry>,
    frame: u64,
    sans: String,
}

impl TextSystem {
    pub fn new() -> Self {
        let (font_system, sans) = load_fonts();
        TextSystem { font_system, swash: SwashCache::new(), cache: HashMap::new(), frame: 0, sans }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        if self.frame % 120 == 0 {
            let f = self.frame;
            self.cache.retain(|_, e| f - e.last_frame < 600);
        }
    }

    pub fn layout(&mut self, text: &str, style: TextStyle) -> TextLayout {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        style.size.to_bits().hash(&mut h);
        style.bold.hash(&mut h);
        style.mono.hash(&mut h);
        style.max_width.map(|w| w.round() as i32).hash(&mut h);
        style.wrap.hash(&mut h);
        let key = h.finish();
        let frame = self.frame;
        if let Some(e) = self.cache.get_mut(&key) {
            e.last_frame = frame;
            return TextLayout { key, w: e.w, h: e.h };
        }
        let line_h = (style.size * 1.3).round();
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(style.size, line_h));
        let family = if style.mono {
            Family::Monospace
        } else if self.sans == "sans-serif" {
            Family::SansSerif
        } else {
            Family::Name(&self.sans)
        };
        let mut attrs = Attrs::new().family(family);
        if style.bold {
            attrs = attrs.weight(Weight::SEMIBOLD);
        }
        buffer.set_wrap(if style.wrap { Wrap::WordOrGlyph } else { Wrap::None });
        if style.max_width.is_some() && !style.wrap {
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        }
        buffer.set_size(style.max_width, None);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        let mut w: f32 = 0.0;
        let mut lines = 0;
        for run in buffer.layout_runs() {
            w = w.max(run.line_w);
            lines += 1;
        }
        let hgt = lines.max(1) as f32 * line_h;
        self.cache.insert(key, Entry { buffer, w, h: hgt, last_frame: frame });
        TextLayout { key, w, h: hgt }
    }

    pub fn buffer(&self, key: TextKey) -> Option<&Buffer> {
        self.cache.get(&key).map(|e| &e.buffer)
    }

    /// Borrow the font system and glyph cache mutably together with read access to buffers.
    pub fn split(&mut self) -> (&mut FontSystem, &mut SwashCache, TextBuffers<'_>) {
        (&mut self.font_system, &mut self.swash, TextBuffers(&self.cache))
    }

    /// X offset of the caret placed before byte `index` of a single-line layout.
    pub fn caret_x(&self, key: TextKey, index: usize) -> f32 {
        let Some(e) = self.cache.get(&key) else { return 0.0 };
        let mut last = 0.0;
        for run in e.buffer.layout_runs() {
            for g in run.glyphs {
                if g.start >= index {
                    return g.x;
                }
                last = g.x + g.w;
            }
        }
        last
    }

    /// Byte index closest to x in a single-line layout.
    pub fn hit_index(&self, key: TextKey, x: f32, text_len: usize) -> usize {
        let Some(e) = self.cache.get(&key) else { return 0 };
        for run in e.buffer.layout_runs() {
            for g in run.glyphs {
                if x < g.x + g.w * 0.5 {
                    return g.start;
                }
            }
        }
        text_len
    }
}

fn load_fonts() -> (FontSystem, String) {
    #[cfg(windows)]
    {
        let mut db = glyphon::fontdb::Database::new();
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let fonts = std::path::Path::new(&dir).join("Fonts");
        for f in [
            "segoeui.ttf", "segoeuib.ttf", "seguisb.ttf", "segoeuil.ttf", "seguisym.ttf", "seguiemj.ttf",
            "consola.ttf", "YuGothM.ttc", "msyh.ttc", "malgun.ttf", "Nirmala.ttc", "Nirmala.ttf",
            "ebrima.ttf", "taile.ttf", "himalaya.ttf", "mmrtext.ttf", "simsun.ttc", "tahoma.ttf",
        ] {
            let p = fonts.join(f);
            if p.exists() {
                let _ = db.load_font_file(&p);
            }
        }
        if db.is_empty() {
            db.load_system_fonts();
        }
        db.set_sans_serif_family("Segoe UI");
        db.set_monospace_family("Consolas");
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".into());
        return (FontSystem::new_with_locale_and_db(locale, db), "Segoe UI".into());
    }
    #[cfg(not(windows))]
    {
        let fs = FontSystem::new();
        let mut sans = String::from("sans-serif");
        for cand in ["Inter", "Noto Sans", "DejaVu Sans", "Liberation Sans", "Cantarell", "Ubuntu"] {
            if fs.db().faces().any(|f| f.families.iter().any(|(n, _)| n == cand)) {
                sans = cand.to_string();
                break;
            }
        }
        (fs, sans)
    }
}
