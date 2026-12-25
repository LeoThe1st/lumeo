//! Fingers. A tap becomes a click, a long press a right click, and a drag
//! scrolls, turns the page or drags like a mouse, depending on what is under
//! the finger. Two fingers zoom.
//!
//! The interface sees one step per frame: it has to learn what is under the
//! pointer before a press, and see the press before the release.

use super::{Btn, Input};
use crate::geom::{Vec2, vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const LONG_PRESS: Duration = Duration::from_millis(500);

/// What a finger can do somewhere on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Under {
    pub scroll_x: bool,
    pub scroll_y: bool,
    pub swipe: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    /// Where the finger went down: tells which list is meant.
    pub start: Vec2,
    pub delta: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pinch {
    pub center: Vec2,
    pub factor: f32,
    pub pan: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swipe {
    pub start: Vec2,
    pub dx: f32,
    /// The finger was lifted: go forward or back.
    pub turn: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Place(Vec2),
    Drag(Vec2),
    Press,
    Release,
    /// Let go without a click.
    Drop,
    RightPress,
    RightRelease,
    Turn(Swipe),
    Leave,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mode {
    #[default]
    Idle,
    /// Down, and it isn't clear yet what for.
    Waiting,
    Drag,
    Scroll {
        x: bool,
    },
    Swipe,
    Pinch,
    /// Nothing more until all fingers are lifted.
    Done,
}

#[derive(Default)]
pub struct Touch {
    mode: Mode,
    fingers: Vec<(u64, Vec2)>,
    start: Vec2,
    since: Option<Instant>,
    last: Vec2,
    last_at: Option<Instant>,
    /// Pixels per second.
    speed: Vec2,
    steps: VecDeque<Step>,
    scroll: Vec2,
    pinch: Option<Pinch>,
    /// A list that keeps moving after the finger is lifted.
    fling: Option<(Vec2, Instant)>,
}

impl Touch {
    pub fn event(&mut self, phase: Phase, id: u64, p: Vec2, now: Instant, scale: f32, under: impl Fn(Vec2) -> Under) {
        match phase {
            Phase::Started => {
                self.fingers.retain(|f| f.0 != id);
                self.fingers.push((id, p));
                if self.fingers.len() == 1 {
                    // a finger on a fast list stops it, nothing else
                    let stops = self.fling.take().is_some_and(|(v, _)| {
                        let u = under(p);
                        v.len() > 200.0 * scale && (v.x != 0.0 && u.scroll_x || v.y != 0.0 && u.scroll_y)
                    });
                    self.mode = if stops { Mode::Done } else { Mode::Waiting };
                    (self.start, self.last, self.speed, self.scroll) = (p, p, Vec2::ZERO, Vec2::ZERO);
                    (self.since, self.last_at) = (Some(now), Some(now));
                    self.steps.push_back(Step::Place(p));
                } else if self.fingers.len() == 2 {
                    match self.mode {
                        Mode::Drag => self.steps.push_back(Step::Drop),
                        Mode::Swipe => self.steps.push_back(Step::Turn(Swipe { start: self.start, dx: 0.0, turn: None })),
                        _ => {}
                    }
                    self.mode = Mode::Pinch;
                }
            }
            Phase::Moved => {
                let Some(i) = self.fingers.iter().position(|f| f.0 == id) else { return };
                let before = self.pair();
                self.fingers[i].1 = p;
                if self.mode == Mode::Pinch {
                    if let (Some((c0, d0)), Some((c1, d1))) = (before, self.pair()) {
                        let near = 20.0 * scale;
                        let n = self.pinch.get_or_insert(Pinch { center: c1, factor: 1.0, pan: Vec2::ZERO });
                        n.center = c1;
                        n.factor *= d1.max(near) / d0.max(near);
                        n.pan += c1 - c0;
                    }
                    return;
                }
                if i != 0 {
                    return;
                }
                let d = p - self.start;
                if self.mode == Mode::Waiting && d.len() > 9.0 * scale {
                    let across = d.x.abs() > d.y.abs();
                    let u = under(self.start);
                    self.mode = if if across { u.scroll_x } else { u.scroll_y } {
                        Mode::Scroll { x: across }
                    } else if across && u.swipe {
                        Mode::Swipe
                    } else {
                        self.steps.push_back(Step::Press);
                        Mode::Drag
                    };
                }
                let step = p - self.last;
                if let Some(t) = self.last_at {
                    let dt = (now - t).as_secs_f32().max(0.001);
                    self.speed = self.speed * 0.4 + step * (0.6 / dt);
                }
                (self.last, self.last_at) = (p, Some(now));
                match self.mode {
                    Mode::Drag => {
                        // only where the finger is now matters
                        if let Some(Step::Drag(q)) = self.steps.back_mut() {
                            *q = p;
                        } else {
                            self.steps.push_back(Step::Drag(p));
                        }
                    }
                    Mode::Scroll { x: true } => self.scroll.x += step.x,
                    Mode::Scroll { x: false } => self.scroll.y += step.y,
                    _ => {}
                }
            }
            Phase::Ended | Phase::Cancelled => {
                let Some(i) = self.fingers.iter().position(|f| f.0 == id) else { return };
                self.fingers.remove(i);
                let ended = phase == Phase::Ended;
                // held still before it was lifted
                let resting = self.last_at.is_none_or(|t| now - t > Duration::from_millis(80));
                let speed = if resting { Vec2::ZERO } else { self.speed };
                match self.mode {
                    Mode::Waiting if ended => self.steps.extend([Step::Press, Step::Release, Step::Leave]),
                    Mode::Waiting => self.steps.push_back(Step::Leave),
                    Mode::Drag => self.steps.extend([if ended { Step::Release } else { Step::Drop }, Step::Leave]),
                    Mode::Scroll { x } if ended => {
                        let v = if x { vec2(speed.x, 0.0) } else { vec2(0.0, speed.y) };
                        if v.len() > 150.0 * scale {
                            self.fling = Some((v, now));
                        }
                    }
                    Mode::Swipe => {
                        let dx = p.x - self.start.x;
                        let far = dx.abs() > 90.0 * scale;
                        let fast = dx.abs() > 24.0 * scale && speed.x.abs() > 400.0 * scale && (speed.x > 0.0) == (dx > 0.0);
                        let turn = (ended && (far || fast)).then_some(dx < 0.0);
                        self.steps.extend([Step::Turn(Swipe { start: self.start, dx: 0.0, turn }), Step::Leave]);
                    }
                    _ => {}
                }
                self.mode = if self.fingers.is_empty() { Mode::Idle } else { Mode::Done };
            }
        }
    }

    /// Middle and distance of the first two fingers.
    fn pair(&self) -> Option<(Vec2, f32)> {
        let [a, b, ..] = self.fingers[..] else { return None };
        Some(((a.1 + b.1) / 2.0, (a.1 - b.1).len()))
    }

    /// Prepare the input of the next frame. True: the left button went down,
    /// the caller counts clicks.
    pub fn step(&mut self, inp: &mut Input, now: Instant, scale: f32) -> bool {
        if self.mode == Mode::Waiting && self.since.is_some_and(|t| now - t >= LONG_PRESS) {
            self.mode = Mode::Done;
            self.steps.extend([Step::RightPress, Step::RightRelease]);
        }
        if let Some(p) = self.pinch.take() {
            inp.pinch = Some(p);
        }
        if let Some((v, t)) = self.fling {
            let dt = (now - t).as_secs_f32().min(0.05);
            self.scroll += v * dt;
            let v = v * (-3.5 * dt).exp();
            self.fling = (v.len() > 25.0 * scale).then_some((v, now));
        }
        if self.scroll != Vec2::ZERO {
            inp.scroll = Some(Scroll { start: self.start, delta: std::mem::take(&mut self.scroll) });
        }
        if self.mode == Mode::Swipe {
            inp.swipe = Some(Swipe { start: self.start, dx: self.last.x - self.start.x, turn: None });
        }
        let (l, r) = (Btn::Left as usize, Btn::Right as usize);
        let Some(s) = self.steps.pop_front() else { return false };
        match s {
            Step::Place(p) => {
                inp.touch = true;
                inp.mouse = p;
                inp.mouse_inside = true;
            }
            Step::Drag(p) => {
                inp.mouse_delta += p - inp.mouse;
                inp.mouse = p;
            }
            Step::Press => {
                inp.down[l] = true;
                inp.pressed[l] = true;
                return true;
            }
            Step::Release => {
                inp.down[l] = false;
                inp.released[l] = true;
            }
            Step::Drop => inp.down[l] = false,
            Step::RightPress => inp.pressed[r] = true,
            Step::RightRelease => inp.released[r] = true,
            Step::Turn(s) => inp.swipe = Some(s),
            Step::Leave => inp.mouse_inside = false,
        }
        false
    }

    /// Another frame is needed even if nothing happens.
    pub fn busy(&self) -> bool {
        !self.steps.is_empty() || self.fling.is_some() || self.scroll != Vec2::ZERO || self.pinch.is_some()
    }

    /// When a finger that stays where it is becomes a long press.
    pub fn wake_at(&self) -> Option<Instant> {
        self.since.filter(|_| self.mode == Mode::Waiting).map(|t| t + LONG_PRESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Hand {
        touch: Touch,
        inp: Input,
        t: Instant,
        under: Under,
        log: Vec<String>,
    }

    impl Hand {
        fn new(under: Under) -> Hand {
            Hand { touch: Touch::default(), inp: Input::default(), t: Instant::now(), under, log: Vec::new() }
        }
        fn ev(&mut self, phase: Phase, id: u64, x: f32, y: f32) {
            self.t += Duration::from_millis(10);
            let u = self.under;
            self.touch.event(phase, id, vec2(x, y), self.t, 1.0, |_| u);
        }
        /// Draw frames until nothing is left to do.
        fn frames(&mut self) -> &mut Hand {
            for _ in 0..500 {
                self.touch.step(&mut self.inp, self.t, 1.0);
                let i = &self.inp;
                let mut note = |on: bool, s: String| {
                    if on {
                        self.log.push(s);
                    }
                };
                note(i.pressed(Btn::Left), format!("press {} {}", i.mouse.x, i.mouse.y));
                note(i.released(Btn::Left), format!("release {} {}", i.mouse.x, i.mouse.y));
                note(i.pressed(Btn::Right), format!("right {} {}", i.mouse.x, i.mouse.y));
                note(i.swipe.is_some_and(|s| s.turn.is_some()), format!("turn {:?}", i.swipe.and_then(|s| s.turn)));
                self.inp.end_frame();
                self.t += Duration::from_millis(16);
                if !self.touch.busy() {
                    break;
                }
            }
            self
        }
    }

    use Phase::*;
    const PLAIN: Under = Under { scroll_x: false, scroll_y: false, swipe: false };

    #[test]
    fn tap_and_long_press() {
        let mut h = Hand::new(PLAIN);
        h.ev(Started, 1, 50.0, 60.0);
        h.ev(Moved, 1, 53.0, 61.0);
        h.ev(Ended, 1, 53.0, 61.0);
        assert_eq!(h.frames().log, ["press 50 60", "release 50 60"]);
        assert!(!h.inp.mouse_inside && !h.inp.down(Btn::Left));

        let mut h = Hand::new(PLAIN);
        h.ev(Started, 1, 50.0, 60.0);
        h.frames();
        assert!(h.touch.wake_at().is_some());
        h.t += LONG_PRESS;
        h.frames();
        h.ev(Ended, 1, 50.0, 60.0);
        assert_eq!(h.frames().log, ["right 50 60"]);
    }

    #[test]
    fn drag_scroll_and_swipe() {
        let mut h = Hand::new(PLAIN);
        h.ev(Started, 1, 50.0, 60.0);
        h.ev(Moved, 1, 80.0, 60.0);
        h.ev(Moved, 1, 90.0, 60.0);
        h.ev(Ended, 1, 90.0, 60.0);
        assert_eq!(h.frames().log, ["press 50 60", "release 90 60"]);

        // a list takes only its own direction
        let list = Under { scroll_y: true, ..PLAIN };
        let mut h = Hand::new(list);
        h.ev(Started, 1, 50.0, 60.0);
        h.ev(Moved, 1, 50.0, 100.0);
        h.touch.step(&mut h.inp, h.t, 1.0);
        assert_eq!(h.inp.scroll, Some(Scroll { start: vec2(50.0, 60.0), delta: vec2(0.0, 40.0) }));
        h.inp.end_frame();
        h.ev(Ended, 1, 50.0, 100.0);
        assert!(h.touch.fling.is_some());
        assert!(h.frames().log.is_empty() && h.touch.fling.is_none());
        let mut h = Hand::new(list);
        h.ev(Started, 1, 50.0, 60.0);
        h.ev(Moved, 1, 90.0, 60.0);
        h.ev(Ended, 1, 90.0, 60.0);
        assert_eq!(h.frames().log.len(), 2);

        for (to, turn) in [(-100.0, "turn Some(true)"), (200.0, "turn Some(false)")] {
            let mut h = Hand::new(Under { swipe: true, ..PLAIN });
            h.ev(Started, 1, 50.0, 60.0);
            h.ev(Moved, 1, to, 65.0);
            h.ev(Ended, 1, to, 65.0);
            assert_eq!(h.frames().log, [turn]);
        }
        // came back: the page stays
        let mut h = Hand::new(Under { swipe: true, ..PLAIN });
        h.ev(Started, 1, 50.0, 60.0);
        h.ev(Moved, 1, 150.0, 60.0);
        h.ev(Moved, 1, 55.0, 60.0);
        h.ev(Ended, 1, 55.0, 60.0);
        assert!(h.frames().log.is_empty());
    }

    #[test]
    fn two_fingers_zoom_and_never_click() {
        let mut h = Hand::new(PLAIN);
        h.ev(Started, 1, 100.0, 100.0);
        h.ev(Started, 2, 200.0, 100.0);
        h.ev(Moved, 1, 50.0, 100.0);
        h.ev(Moved, 2, 250.0, 100.0);
        h.touch.step(&mut h.inp, h.t, 1.0);
        let p = h.inp.pinch.unwrap();
        assert!((p.factor - 2.0).abs() < 0.001 && p.center == vec2(150.0, 100.0) && p.pan.len() < 0.001, "{p:?}");
        h.inp.end_frame();
        h.ev(Ended, 1, 50.0, 100.0);
        h.ev(Moved, 2, 150.0, 300.0);
        h.ev(Ended, 2, 150.0, 300.0);
        assert!(h.frames().log.is_empty());
        assert_eq!(h.touch.mode, Mode::Idle);
    }
}
