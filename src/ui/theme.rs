use crate::geom::Color;

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Behind the media.
    pub canvas: Color,
    /// Title bar, panels.
    pub chrome: Color,
    /// Active tab / raised panels.
    pub raised: Color,
    /// Menus, dialogs, palette.
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub text_dim: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub hover: Color,
    pub press: Color,
    pub danger: Color,
    pub shadow: Color,
    /// Semi-transparent backdrop for controls drawn over media.
    pub scrim: Color,
    pub selection: Color,
    pub checker1: Color,
    pub checker2: Color,
}

impl Theme {
    pub fn dark() -> Theme {
        Theme {
            dark: true,
            canvas: Color::hex(0x111113),
            chrome: Color::hex(0x1c1c1f),
            raised: Color::hex(0x2a2a2e),
            surface: Color::hex(0x252529),
            border: Color::rgba(1.0, 1.0, 1.0, 0.09),
            text: Color::hex(0xf2f2f4),
            text_dim: Color::hex(0xb4b4bb),
            text_faint: Color::hex(0x7c7c85),
            accent: Color::hex(0x5b8cff),
            on_accent: Color::WHITE,
            hover: Color::rgba(1.0, 1.0, 1.0, 0.07),
            press: Color::rgba(1.0, 1.0, 1.0, 0.12),
            danger: Color::hex(0xe5484d),
            shadow: Color::rgba(0.0, 0.0, 0.0, 0.5),
            scrim: Color::rgba(0.06, 0.06, 0.07, 0.78),
            selection: Color::rgba(0.36, 0.55, 1.0, 0.28),
            checker1: Color::hex(0x2c2c30),
            checker2: Color::hex(0x232326),
        }
    }

    pub fn light() -> Theme {
        Theme {
            dark: false,
            canvas: Color::hex(0xf3f3f5),
            chrome: Color::hex(0xe7e7ea),
            raised: Color::hex(0xfbfbfc),
            surface: Color::hex(0xffffff),
            border: Color::rgba(0.0, 0.0, 0.0, 0.11),
            text: Color::hex(0x1b1b1f),
            text_dim: Color::hex(0x4f4f57),
            text_faint: Color::hex(0x85858d),
            accent: Color::hex(0x2f6bff),
            on_accent: Color::WHITE,
            hover: Color::rgba(0.0, 0.0, 0.0, 0.06),
            press: Color::rgba(0.0, 0.0, 0.0, 0.11),
            danger: Color::hex(0xd93036),
            shadow: Color::rgba(0.0, 0.0, 0.0, 0.22),
            scrim: Color::rgba(0.98, 0.98, 0.99, 0.86),
            selection: Color::rgba(0.18, 0.42, 1.0, 0.22),
            checker1: Color::hex(0xffffff),
            checker2: Color::hex(0xe4e4e8),
        }
    }
}
