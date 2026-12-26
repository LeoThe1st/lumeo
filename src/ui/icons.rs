//! Vector icons drawn from SDF primitives on a 16x16 design grid.

use crate::geom::{Color, Rect, Vec2, vec2};
use crate::gfx::DrawList;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Close,
    Minimize,
    Maximize,
    Restore,
    Plus,
    Minus,
    More,
    Menu,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Play,
    Pause,
    Volume,
    VolumeLow,
    Mute,
    Fullscreen,
    ExitFullscreen,
    Folder,
    Image,
    Video,
    Audio,
    Pin,
    Search,
    Gear,
    RotateLeft,
    RotateRight,
    FlipH,
    FlipV,
    Crop,
    Level,
    Undo,
    Redo,
    Save,
    Trash,
    Info,
    Grid,
    Film,
    Book,
    Loop,
    Check,
    Scissors,
    Camera,
    Sliders,
    Resize,
    Warning,
    Clock,
    Subtitles,
    Chapters,
    Keyboard,
    StepBack,
    StepForward,
    Copy,
    External,
    Raw,
    Speed,
    Window,
    Star,
    StarEmpty,
    /// Picked.
    Flag,
    /// Rejected.
    FlagX,
    Filter,
    Compare,
}

pub fn draw_icon(dl: &mut DrawList, icon: Icon, rect: Rect, color: Color) {
    let size = rect.w().min(rect.h());
    let s = size / 16.0;
    let c = rect.center();
    let p = |x: f32, y: f32| -> Vec2 { vec2(c.x + (x - 8.0) * s, c.y + (y - 8.0) * s) };
    let lw = (1.35 * s).max(1.15);
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| -> Rect {
        let a = p(x0, y0);
        let b = p(x1, y1);
        Rect::new(a.x, a.y, b.x, b.y)
    };
    let outline = |dl: &mut DrawList, rr: Rect, rad: f32| {
        dl.rect_border(rr, Color::TRANSPARENT, rad, lw, color);
    };
    match icon {
        Icon::Star | Icon::StarEmpty => {
            // outer and inner corners of a five-pointed star
            let at = |k: i32, rad: f32| {
                let a = -FRAC_PI_2 + k as f32 * PI / 5.0;
                p(8.0 + rad * a.cos(), 8.7 + rad * a.sin())
            };
            let (outer, inner) = (|k: i32| at(k * 2, 7.6), |k: i32| at(k * 2 + 1, 7.6 * 0.382));
            if icon == Icon::Star {
                // each point reaches deep into the middle, so no seams show
                for k in 0..5 {
                    dl.tri(outer(k), inner(k + 1), inner(k + 3), color);
                }
            } else {
                for k in 0..5 {
                    dl.polyline(&[outer(k), inner(k), outer(k + 1)], lw * 0.75, color);
                }
            }
        }
        Icon::Flag | Icon::FlagX => {
            dl.line(p(4.0, 2.5), p(4.0, 14.0), lw, color);
            if icon == Icon::Flag {
                dl.rect(r(4.0, 2.5, 13.0, 9.5), color, 0.8 * s);
            } else {
                outline(dl, r(4.0, 2.5, 13.0, 9.5), 0.8 * s);
                dl.line(p(6.7, 4.2), p(10.3, 7.8), lw * 0.85, color);
                dl.line(p(10.3, 4.2), p(6.7, 7.8), lw * 0.85, color);
            }
        }
        Icon::Filter => {
            dl.polyline(&[p(2.5, 3.0), p(13.5, 3.0), p(9.5, 8.2), p(9.5, 13.5), p(6.5, 11.8), p(6.5, 8.2), p(2.5, 3.0)], lw * 0.9, color)
        }
        Icon::Compare => {
            outline(dl, r(2.0, 3.0, 7.2, 13.0), 1.2 * s);
            outline(dl, r(8.8, 3.0, 14.0, 13.0), 1.2 * s);
        }
        Icon::Close => {
            dl.line(p(4.0, 4.0), p(12.0, 12.0), lw, color);
            dl.line(p(12.0, 4.0), p(4.0, 12.0), lw, color);
        }
        Icon::Minimize => dl.line(p(3.5, 8.0), p(12.5, 8.0), lw * 0.85, color),
        Icon::Maximize => outline(dl, r(3.5, 3.5, 12.5, 12.5), 1.5 * s),
        Icon::Restore => {
            outline(dl, r(3.5, 5.5, 10.5, 12.5), 1.2 * s);
            dl.polyline(&[p(5.5, 3.5), p(12.5, 3.5), p(12.5, 10.5)], lw * 0.85, color);
        }
        Icon::Minus => dl.line(p(3.0, 8.0), p(13.0, 8.0), lw, color),
        Icon::Plus => {
            dl.line(p(8.0, 3.0), p(8.0, 13.0), lw, color);
            dl.line(p(3.0, 8.0), p(13.0, 8.0), lw, color);
        }
        Icon::More => {
            for x in [3.5, 8.0, 12.5] {
                dl.circle(p(x, 8.0), 1.3 * s, color);
            }
        }
        Icon::Menu => {
            for y in [4.5, 8.0, 11.5] {
                dl.line(p(3.0, y), p(13.0, y), lw, color);
            }
        }
        Icon::ChevronLeft => dl.polyline(&[p(10.0, 3.0), p(5.0, 8.0), p(10.0, 13.0)], lw, color),
        Icon::ChevronRight => dl.polyline(&[p(6.0, 3.0), p(11.0, 8.0), p(6.0, 13.0)], lw, color),
        Icon::ChevronDown => dl.polyline(&[p(3.5, 6.0), p(8.0, 10.5), p(12.5, 6.0)], lw, color),
        Icon::ChevronUp => dl.polyline(&[p(3.5, 10.0), p(8.0, 5.5), p(12.5, 10.0)], lw, color),
        Icon::Play => dl.tri(p(4.5, 2.5), p(13.5, 8.0), p(4.5, 13.5), color),
        Icon::Pause => {
            dl.rect(r(4.0, 3.0, 6.8, 13.0), color, 0.8 * s);
            dl.rect(r(9.2, 3.0, 12.0, 13.0), color, 0.8 * s);
        }
        Icon::Volume | Icon::VolumeLow | Icon::Mute => {
            dl.rect(r(2.0, 6.0, 5.0, 10.0), color, 0.5 * s);
            dl.tri(p(3.5, 8.0), p(8.5, 3.0), p(8.5, 13.0), color);
            match icon {
                Icon::Volume => {
                    dl.arc(p(8.0, 8.0), 3.0 * s, lw, -0.9, 1.8, color);
                    dl.arc(p(8.0, 8.0), 5.8 * s, lw, -0.9, 1.8, color);
                }
                Icon::VolumeLow => dl.arc(p(8.0, 8.0), 3.0 * s, lw, -0.9, 1.8, color),
                _ => {
                    dl.line(p(10.5, 6.0), p(14.5, 10.0), lw, color);
                    dl.line(p(14.5, 6.0), p(10.5, 10.0), lw, color);
                }
            }
        }
        Icon::Fullscreen => {
            dl.polyline(&[p(3.0, 6.5), p(3.0, 3.0), p(6.5, 3.0)], lw, color);
            dl.polyline(&[p(9.5, 3.0), p(13.0, 3.0), p(13.0, 6.5)], lw, color);
            dl.polyline(&[p(13.0, 9.5), p(13.0, 13.0), p(9.5, 13.0)], lw, color);
            dl.polyline(&[p(6.5, 13.0), p(3.0, 13.0), p(3.0, 9.5)], lw, color);
        }
        Icon::ExitFullscreen => {
            dl.polyline(&[p(3.0, 6.0), p(6.0, 6.0), p(6.0, 3.0)], lw, color);
            dl.polyline(&[p(10.0, 3.0), p(10.0, 6.0), p(13.0, 6.0)], lw, color);
            dl.polyline(&[p(13.0, 10.0), p(10.0, 10.0), p(10.0, 13.0)], lw, color);
            dl.polyline(&[p(6.0, 13.0), p(6.0, 10.0), p(3.0, 10.0)], lw, color);
        }
        Icon::Folder => {
            dl.polyline(&[p(2.0, 12.5), p(2.0, 3.5), p(6.0, 3.5), p(7.5, 5.0), p(14.0, 5.0), p(14.0, 12.5), p(2.0, 12.5)], lw, color);
            dl.line(p(2.0, 7.0), p(14.0, 7.0), lw * 0.8, color);
        }
        Icon::Image => {
            outline(dl, r(2.0, 3.0, 14.0, 13.0), 1.5 * s);
            dl.circle(p(10.5, 6.3), 1.3 * s, color);
            dl.polyline(&[p(2.5, 11.5), p(6.0, 7.5), p(9.0, 10.5), p(10.5, 9.0), p(13.5, 12.0)], lw, color);
        }
        Icon::Video => {
            outline(dl, r(1.5, 4.0, 10.5, 12.0), 1.5 * s);
            dl.polyline(&[p(10.5, 7.0), p(14.5, 4.8), p(14.5, 11.2), p(10.5, 9.0)], lw, color);
        }
        Icon::Audio => {
            dl.line(p(6.5, 12.0), p(6.5, 3.0), lw, color);
            dl.line(p(6.5, 3.0), p(13.0, 2.0), lw, color);
            dl.line(p(13.0, 2.0), p(13.0, 11.0), lw, color);
            dl.circle(p(4.8, 12.2), 1.9 * s, color);
            dl.circle(p(11.3, 11.2), 1.9 * s, color);
        }
        Icon::Pin => {
            dl.polyline(&[p(5.5, 2.5), p(10.5, 2.5)], lw, color);
            dl.polyline(&[p(6.5, 2.5), p(6.0, 7.0), p(4.0, 9.5), p(12.0, 9.5), p(10.0, 7.0), p(9.5, 2.5)], lw, color);
            dl.line(p(8.0, 9.5), p(8.0, 14.0), lw, color);
        }
        Icon::Search => {
            dl.ring(p(7.0, 7.0), 4.3 * s, lw, color);
            dl.line(p(10.2, 10.2), p(14.0, 14.0), lw * 1.2, color);
        }
        Icon::Gear => {
            dl.ring(p(8.0, 8.0), 2.2 * s, lw, color);
            dl.ring(p(8.0, 8.0), 4.8 * s, lw, color);
            for i in 0..8 {
                let a = i as f32 * TAU / 8.0;
                let (sn, cs) = a.sin_cos();
                dl.line(p(8.0 + cs * 5.0, 8.0 + sn * 5.0), p(8.0 + cs * 6.8, 8.0 + sn * 6.8), lw * 1.5, color);
            }
        }
        Icon::RotateLeft | Icon::RotateRight | Icon::Undo | Icon::Redo | Icon::Loop => {
            let flip = matches!(icon, Icon::RotateRight | Icon::Redo);
            let q = |x: f32, y: f32| if flip { p(16.0 - x, y) } else { p(x, y) };
            match icon {
                Icon::Undo | Icon::Redo => {
                    dl.polyline(&[q(3.0, 6.0), q(10.0, 6.0)], lw, color);
                    let cc = q(10.0, 9.5);
                    let start = if flip { PI / 2.0 } else { -PI / 2.0 };
                    dl.arc(cc, 3.5 * s, lw, start, PI, color);
                    dl.line(q(10.0, 13.0), q(6.0, 13.0), lw, color);
                    dl.polyline(&[q(5.5, 3.5), q(3.0, 6.0), q(5.5, 8.5)], lw, color);
                }
                Icon::Loop => {
                    dl.arc(p(8.0, 8.0), 5.0 * s, lw, 0.4, TAU - 1.3, color);
                    dl.tri(p(13.8, 3.6), p(14.2, 8.4), p(9.9, 6.2), color);
                }
                _ => {
                    let start = if flip { -PI - 0.2 } else { -0.4 };
                    dl.arc(p(8.0, 9.0), 5.0 * s, lw, start + PI * 0.15, PI * 1.45, color);
                    dl.tri(q(1.2, 4.8), q(6.8, 4.6), q(3.6, 9.6), color);
                }
            }
        }
        Icon::FlipH => {
            dl.line(p(8.0, 2.0), p(8.0, 14.0), lw * 0.7, color);
            dl.polyline(&[p(6.0, 4.0), p(2.0, 12.0), p(6.0, 12.0), p(6.0, 4.0)], lw, color);
            dl.tri(p(10.0, 4.0), p(14.0, 12.0), p(10.0, 12.0), color);
        }
        Icon::FlipV => {
            dl.line(p(2.0, 8.0), p(14.0, 8.0), lw * 0.7, color);
            dl.polyline(&[p(4.0, 6.0), p(12.0, 2.0), p(12.0, 6.0), p(4.0, 6.0)], lw, color);
            dl.tri(p(4.0, 10.0), p(12.0, 14.0), p(12.0, 10.0), color);
        }
        Icon::Crop => {
            dl.polyline(&[p(4.5, 1.5), p(4.5, 11.5), p(14.5, 11.5)], lw, color);
            dl.polyline(&[p(1.5, 4.5), p(11.5, 4.5), p(11.5, 14.5)], lw, color);
        }
        Icon::Level => {
            dl.line(p(1.5, 10.6), p(14.5, 6.4), lw, color);
            dl.line(p(1.5, 13.5), p(14.5, 13.5), lw, color.alpha(0.6));
            dl.circle(p(6.0, 4.0), 1.7 * s, color);
        }
        Icon::Save => {
            dl.polyline(&[p(2.5, 2.5), p(11.0, 2.5), p(13.5, 5.0), p(13.5, 13.5), p(2.5, 13.5), p(2.5, 2.5)], lw, color);
            outline(dl, r(5.0, 9.0, 11.0, 13.5), 0.5 * s);
            dl.line(p(5.5, 2.5), p(5.5, 5.5), lw, color);
            dl.line(p(5.5, 5.5), p(10.0, 5.5), lw, color);
        }
        Icon::Trash => {
            dl.line(p(2.5, 4.0), p(13.5, 4.0), lw, color);
            dl.polyline(&[p(6.0, 4.0), p(6.0, 2.0), p(10.0, 2.0), p(10.0, 4.0)], lw, color);
            dl.polyline(&[p(4.0, 4.0), p(4.8, 14.0), p(11.2, 14.0), p(12.0, 4.0)], lw, color);
            dl.line(p(6.8, 7.0), p(7.0, 11.5), lw * 0.8, color);
            dl.line(p(9.2, 7.0), p(9.0, 11.5), lw * 0.8, color);
        }
        Icon::Info => {
            dl.ring(p(8.0, 8.0), 6.2 * s, lw, color);
            dl.circle(p(8.0, 5.0), 1.0 * s, color);
            dl.line(p(8.0, 7.5), p(8.0, 11.5), lw * 1.1, color);
        }
        Icon::Grid => {
            for (x, y) in [(2.5, 2.5), (9.0, 2.5), (2.5, 9.0), (9.0, 9.0)] {
                outline(dl, r(x, y, x + 4.5, y + 4.5), 1.0 * s);
            }
        }
        Icon::Film => {
            outline(dl, r(2.0, 3.0, 14.0, 13.0), 1.2 * s);
            dl.line(p(5.0, 3.0), p(5.0, 13.0), lw * 0.8, color);
            dl.line(p(11.0, 3.0), p(11.0, 13.0), lw * 0.8, color);
            for y in [5.5, 8.0, 10.5] {
                dl.line(p(2.5, y), p(4.5, y), lw * 0.7, color);
                dl.line(p(11.5, y), p(13.5, y), lw * 0.7, color);
            }
        }
        Icon::Book => {
            dl.polyline(&[p(8.0, 4.0), p(5.0, 2.8), p(1.5, 3.0), p(1.5, 12.5), p(5.0, 12.3), p(8.0, 13.5)], lw, color);
            dl.polyline(&[p(8.0, 4.0), p(11.0, 2.8), p(14.5, 3.0), p(14.5, 12.5), p(11.0, 12.3), p(8.0, 13.5)], lw, color);
            dl.line(p(8.0, 4.0), p(8.0, 13.5), lw, color);
        }
        Icon::Check => dl.polyline(&[p(3.0, 8.5), p(6.5, 12.0), p(13.0, 4.5)], lw * 1.1, color),
        Icon::Scissors => {
            dl.ring(p(4.5, 11.5), 2.2 * s, lw, color);
            dl.ring(p(11.5, 11.5), 2.2 * s, lw, color);
            dl.line(p(6.0, 10.0), p(12.0, 2.0), lw, color);
            dl.line(p(10.0, 10.0), p(4.0, 2.0), lw, color);
        }
        Icon::Camera => {
            dl.polyline(&[p(1.5, 5.0), p(4.5, 5.0), p(6.0, 3.0), p(10.0, 3.0), p(11.5, 5.0), p(14.5, 5.0), p(14.5, 13.0), p(1.5, 13.0), p(1.5, 5.0)], lw, color);
            dl.ring(p(8.0, 8.8), 2.6 * s, lw, color);
        }
        Icon::Sliders => {
            for (y, x) in [(4.0, 10.5), (8.0, 5.0), (12.0, 9.0)] {
                dl.line(p(2.0, y), p(14.0, y), lw * 0.8, color);
                dl.circle(p(x, y), 1.9 * s, color);
            }
        }
        Icon::Resize => {
            outline(dl, r(2.0, 2.0, 14.0, 14.0), 1.0 * s);
            dl.line(p(5.0, 11.0), p(11.0, 5.0), lw, color);
            dl.polyline(&[p(7.5, 5.0), p(11.0, 5.0), p(11.0, 8.5)], lw, color);
        }
        Icon::Warning => {
            dl.polyline(&[p(8.0, 2.0), p(14.5, 13.5), p(1.5, 13.5), p(8.0, 2.0)], lw, color);
            dl.line(p(8.0, 6.0), p(8.0, 9.5), lw * 1.1, color);
            dl.circle(p(8.0, 11.6), 0.9 * s, color);
        }
        Icon::Subtitles => {
            outline(dl, r(1.5, 3.0, 14.5, 13.0), 1.6 * s);
            dl.line(p(4.0, 7.6), p(5.6, 7.6), lw, color);
            dl.line(p(7.4, 7.6), p(12.0, 7.6), lw, color);
            dl.line(p(4.0, 10.4), p(8.6, 10.4), lw, color);
            dl.line(p(10.4, 10.4), p(12.0, 10.4), lw, color);
        }
        Icon::Chapters => {
            for y in [4.0, 8.0, 12.0] {
                dl.circle(p(3.0, y), 1.0 * s, color);
                dl.line(p(5.8, y), p(13.8, y), lw, color);
            }
        }
        Icon::Clock => {
            dl.ring(p(8.0, 8.0), 6.0 * s, lw, color);
            dl.polyline(&[p(8.0, 4.5), p(8.0, 8.0), p(10.5, 9.5)], lw, color);
        }
        Icon::Keyboard => {
            outline(dl, r(1.5, 4.0, 14.5, 12.0), 1.2 * s);
            for x in [4.0, 6.7, 9.3, 12.0] {
                dl.circle(p(x, 6.8), 0.7 * s, color);
            }
            dl.line(p(5.0, 9.5), p(11.0, 9.5), lw, color);
        }
        Icon::StepBack => {
            dl.line(p(4.0, 3.5), p(4.0, 12.5), lw * 1.2, color);
            dl.tri(p(12.5, 3.0), p(5.5, 8.0), p(12.5, 13.0), color);
        }
        Icon::StepForward => {
            dl.line(p(12.0, 3.5), p(12.0, 12.5), lw * 1.2, color);
            dl.tri(p(3.5, 3.0), p(10.5, 8.0), p(3.5, 13.0), color);
        }
        Icon::Copy => {
            outline(dl, r(5.0, 5.0, 13.5, 13.5), 1.2 * s);
            dl.polyline(&[p(3.0, 10.5), p(2.5, 10.5), p(2.5, 2.5), p(10.5, 2.5), p(10.5, 3.0)], lw, color);
        }
        Icon::External => {
            dl.polyline(&[p(7.0, 3.0), p(3.0, 3.0), p(3.0, 13.0), p(13.0, 13.0), p(13.0, 9.0)], lw, color);
            dl.line(p(8.0, 8.0), p(13.5, 2.5), lw, color);
            dl.polyline(&[p(9.5, 2.5), p(13.5, 2.5), p(13.5, 6.5)], lw, color);
        }
        Icon::Raw => {
            outline(dl, r(1.5, 3.5, 14.5, 12.5), 1.5 * s);
            dl.ring(p(8.0, 8.0), 2.8 * s, lw, color);
            dl.circle(p(12.0, 5.6), 0.8 * s, color);
        }
        Icon::Speed => {
            dl.arc(p(8.0, 10.0), 6.0 * s, lw, PI, PI, color);
            dl.line(p(8.0, 10.0), p(11.5, 6.0), lw * 1.1, color);
            dl.circle(p(8.0, 10.0), 1.2 * s, color);
        }
        Icon::Window => {
            outline(dl, r(2.0, 3.0, 14.0, 13.0), 1.2 * s);
            dl.line(p(2.0, 5.8), p(14.0, 5.8), lw, color);
        }
    }
    let _ = FRAC_PI_2;
}
