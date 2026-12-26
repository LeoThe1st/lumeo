//! Commands, default key bindings and chord parsing/matching.

use crate::ui::KeyPress;
use std::collections::HashMap;
use winit::keyboard::{KeyCode, NamedKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum When {
    Always,
    Image,
    Av,
}

macro_rules! commands {
    ($($name:ident = $id:literal, $when:ident, [$($key:literal),*];)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Command { $($name),* }
        impl Command {
            pub const ALL: &'static [Command] = &[$(Command::$name),*];
            pub fn id(self) -> &'static str { match self { $(Command::$name => $id),* } }
            pub fn when(self) -> When { match self { $(Command::$name => When::$when),* } }
            pub fn default_keys(self) -> &'static [&'static str] { match self { $(Command::$name => &[$($key),*]),* } }
            pub fn from_id(id: &str) -> Option<Command> { match id { $($id => Some(Command::$name),)* _ => None } }
        }
    };
}

commands! {
    OpenFile = "file.open", Always, ["Ctrl+O"];
    OpenFolder = "file.openFolder", Always, ["Ctrl+Shift+O"];
    Save = "file.save", Always, ["Ctrl+S"];
    SaveAs = "file.saveAs", Always, ["Ctrl+Shift+S"];
    SaveFrame = "media.saveFrame", Av, ["Ctrl+Alt+S"];
    Delete = "file.delete", Always, ["Delete"];
    DeleteRejected = "file.deleteRejected", Always, ["Ctrl+Delete"];
    CopyTo = "file.copyTo", Always, ["Shift+C"];
    MoveTo = "file.moveTo", Always, ["Shift+M"];
    Rename = "file.rename", Always, ["F2"];
    Reveal = "file.reveal", Always, ["Shift+Alt+R"];
    Properties = "file.properties", Always, ["Alt+Enter"];
    CopyImage = "edit.copy", Always, ["Ctrl+C"];
    CopyPath = "file.copyPath", Always, ["Ctrl+Shift+C"];
    Paste = "edit.paste", Always, ["Ctrl+V"];
    SetWallpaper = "file.setWallpaper", Image, [];
    OpenExternal = "file.openExternal", Always, [];
    Next = "nav.next", Always, ["Tab", "PageDown"];
    Prev = "nav.prev", Always, ["Shift+Tab", "PageUp"];
    NextImage = "nav.nextImage", Image, ["Right"];
    PrevImage = "nav.prevImage", Image, ["Left"];
    NextSameType = "nav.nextSameType", Always, ["Ctrl+Right"];
    PrevSameType = "nav.prevSameType", Always, ["Ctrl+Left"];
    First = "nav.first", Image, ["Home"];
    Last = "nav.last", Image, ["End"];
    Back = "nav.back", Always, ["Alt+Left"];
    Forward = "nav.forward", Always, ["Alt+Right"];
    ZoomIn = "view.zoomIn", Always, ["Ctrl+=", "=", "NumAdd"];
    ZoomOut = "view.zoomOut", Always, ["Ctrl+-", "-", "NumSub"];
    ZoomFit = "view.zoomFit", Always, ["0", "Ctrl+0"];
    Zoom25 = "view.zoom25", Always, ["Alt+1"];
    Zoom50 = "view.zoom50", Always, ["Alt+2"];
    Zoom100 = "view.zoom100", Always, ["Alt+3", "Ctrl+1"];
    Zoom200 = "view.zoom200", Always, ["Alt+4"];
    FitWindow = "view.fitWindow", Always, ["Alt+5"];
    Loupe = "view.loupe", Image, ["Z"];
    Fullscreen = "view.fullscreen", Always, ["F11"];
    ToggleFilmstrip = "view.filmstrip", Always, ["F"];
    Gallery = "view.gallery", Always, ["Ctrl+E"];
    Reading = "view.reading", Image, ["B"];
    ReadingLayout = "view.readingLayout", Image, ["Shift+B"];
    ReadingDirection = "view.readingDirection", Image, ["Ctrl+B"];
    ToggleTimeline = "view.timeline", Always, ["T"];
    Info = "view.info", Always, ["Ctrl+I"];
    Slideshow = "view.slideshow", Always, ["F5"];
    ToggleTheme = "view.toggleTheme", Always, [];
    CloseTab = "tab.close", Always, ["Ctrl+W", "Ctrl+F4"];
    NextTab = "tab.next", Always, ["Ctrl+Tab"];
    PrevTab = "tab.prev", Always, ["Ctrl+Shift+Tab"];
    ReopenTab = "tab.reopen", Always, ["Ctrl+Shift+T"];
    DuplicateTab = "tab.duplicate", Always, [];
    NewWindow = "window.new", Always, ["Ctrl+N"];
    MoveTabToNewWindow = "tab.moveToNewWindow", Always, ["Ctrl+Shift+N"];
    Palette = "search.palette", Always, ["Ctrl+Shift+P", "F1"];
    QuickOpen = "search.quickOpen", Always, ["Ctrl+P", "Ctrl+T"];
    SearchFolders = "search.folders", Always, ["Ctrl+Shift+F"];
    SearchCurrent = "search.currentFolder", Always, ["Ctrl+G"];
    SearchSubfolders = "search.subfolders", Always, ["Ctrl+Shift+G"];
    Undo = "edit.undo", Always, ["Ctrl+Z"];
    Redo = "edit.redo", Always, ["Ctrl+Shift+Z"];
    Crop = "edit.crop", Always, ["Ctrl+Y"];
    RotateLeft = "edit.rotateLeft", Image, ["L"];
    RotateRight = "edit.rotateRight", Image, ["R"];
    FlipH = "edit.flipH", Image, ["H"];
    FlipV = "edit.flipV", Image, ["V"];
    Resize = "edit.resize", Image, ["Ctrl+R"];
    Adjust = "edit.adjust", Image, ["A"];
    CopyAdjust = "edit.copyAdjust", Image, ["Ctrl+Alt+C"];
    PasteAdjust = "edit.pasteAdjust", Image, ["Ctrl+Alt+V"];
    ResetAdjust = "edit.resetAdjust", Image, [];
    CropMode = "edit.cropMode", Image, ["C"];
    Straighten = "edit.straighten", Image, ["Shift+R"];
    Rate1 = "mark.rate1", Image, ["1"];
    Rate2 = "mark.rate2", Image, ["2"];
    Rate3 = "mark.rate3", Image, ["3"];
    Rate4 = "mark.rate4", Image, ["4"];
    Rate5 = "mark.rate5", Image, ["5"];
    RateNone = "mark.rateNone", Image, ["`"];
    Pick = "mark.pick", Image, ["P"];
    Reject = "mark.reject", Image, ["X"];
    Unflag = "mark.unflag", Image, ["U"];
    Filter = "view.filter", Always, ["Shift+F"];
    SwitchPair = "view.switchPair", Image, ["W"];
    Compare = "view.compare", Image, ["N"];
    Clipping = "view.clipping", Image, ["J"];
    Revert = "edit.revert", Always, [];
    SelectAll = "edit.selectAll", Always, ["Ctrl+A"];
    ClearSelection = "edit.clearSelection", Always, [];
    PlayPause = "media.playPause", Av, ["Space", "K"];
    SeekBack = "media.seekBack", Av, ["Left", "J"];
    SeekForward = "media.seekForward", Av, ["Right", "L"];
    SeekBackLong = "media.seekBackLong", Av, ["Shift+Left"];
    SeekForwardLong = "media.seekForwardLong", Av, ["Shift+Right"];
    FrameBack = "media.frameBack", Av, [","];
    FrameForward = "media.frameForward", Av, ["."];
    SpeedDown = "media.speedDown", Av, ["Ctrl+,"];
    SpeedUp = "media.speedUp", Av, ["Ctrl+."];
    SpeedReset = "media.speedReset", Av, ["/"];
    Mute = "media.mute", Av, ["M"];
    VolumeUp = "media.volumeUp", Av, ["Up"];
    VolumeDown = "media.volumeDown", Av, ["Down"];
    GainUp = "media.gainUp", Av, ["Shift+Up"];
    GainDown = "media.gainDown", Av, ["Shift+Down"];
    MarkIn = "media.markIn", Av, ["I"];
    MarkOut = "media.markOut", Av, ["O"];
    ToggleLoop = "media.loop", Av, ["Ctrl+L"];
    CycleAudio = "media.cycleAudio", Av, ["Shift+A"];
    CycleSubtitle = "media.cycleSubtitle", Av, ["S"];
    OpenSubtitles = "media.openSubtitles", Av, [];
    SubsEarlier = "media.subsEarlier", Av, ["G"];
    SubsLater = "media.subsLater", Av, ["H"];
    PrevChapter = "media.prevChapter", Av, ["Shift+PageUp"];
    NextChapter = "media.nextChapter", Av, ["Shift+PageDown"];
    Export = "media.export", Always, ["Ctrl+Shift+E"];
    Settings = "app.settings", Always, ["Ctrl+K Ctrl+,"];
    Keybindings = "app.keybindings", Always, ["Ctrl+K Ctrl+S"];
    About = "app.about", Always, [];
    CheckUpdates = "app.checkUpdates", Always, [];
    Quit = "app.quit", Always, ["Ctrl+Q"];
    PinFolder = "gallery.pinFolder", Always, [];
    SortName = "sort.name", Always, [];
    SortModified = "sort.modified", Always, [];
    SortSize = "sort.size", Always, [];
    SortType = "sort.type", Always, [];
    SortExplorer = "sort.explorer", Always, [];
    SortReverse = "sort.reverse", Always, [];
    RegisterAssoc = "app.registerAssoc", Always, [];
    OpenLog = "app.openLog", Always, [];
    Escape = "app.escape", Always, ["Escape"];
}

impl Command {
    /// Makes sense above a dialog.
    pub fn above_dialogs(self) -> bool {
        use Command::*;
        matches!(
            self,
            Escape | Palette | QuickOpen | SearchFolders | SearchCurrent | SearchSubfolders | Gallery | Fullscreen | Settings | Keybindings | Quit | NewWindow
        )
    }

    /// Works on what is selected in the gallery.
    pub fn on_selection(self) -> bool {
        use Command::*;
        matches!(
            self,
            Rate1 | Rate2 | Rate3 | Rate4 | Rate5 | RateNone | Pick | Reject | Unflag | Filter | Compare | SelectAll | Delete | DeleteRejected | CopyTo | MoveTo | Rename | Export | CopyAdjust | PasteAdjust | ResetAdjust
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl Chord {
    pub fn parse(s: &str) -> Option<Chord> {
        let mut c = Chord { ctrl: false, shift: false, alt: false, key: String::new() };
        let s = s.trim();
        // allow "Ctrl++" style
        let parts: Vec<&str> = if let Some(stripped) = s.strip_suffix("++") {
            let mut v: Vec<&str> = stripped.split('+').collect();
            v.push("+");
            v
        } else {
            s.split('+').collect()
        };
        for p in parts {
            match p.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" | "option" => c.alt = true,
                "" => {}
                _ => c.key = normalize_key(p.trim()),
            }
        }
        if c.key.is_empty() { None } else { Some(c) }
    }

    pub fn from_press(k: &KeyPress) -> Option<Chord> {
        let key = key_name(k)?;
        Some(Chord { ctrl: k.mods.control_key(), shift: k.mods.shift_key(), alt: k.mods.alt_key(), key })
    }

    pub fn display(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(&self.key);
        s
    }
}

fn normalize_key(k: &str) -> String {
    let l = k.to_ascii_lowercase();
    match l.as_str() {
        "esc" => "Escape".into(),
        "del" => "Delete".into(),
        "pgup" => "PageUp".into(),
        "pgdn" => "PageDown".into(),
        "return" => "Enter".into(),
        "arrowleft" => "Left".into(),
        "arrowright" => "Right".into(),
        "arrowup" => "Up".into(),
        "arrowdown" => "Down".into(),
        _ => {
            if k.chars().count() == 1 {
                k.to_ascii_uppercase()
            } else {
                let mut c = k.chars();
                match c.next() {
                    Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                    None => String::new(),
                }
            }
        }
    }
}

/// Layout-independent key name (physical key for characters).
pub fn key_name(k: &KeyPress) -> Option<String> {
    if let Some(n) = k.named {
        let s = match n {
            NamedKey::ArrowLeft => "Left",
            NamedKey::ArrowRight => "Right",
            NamedKey::ArrowUp => "Up",
            NamedKey::ArrowDown => "Down",
            NamedKey::Tab => "Tab",
            NamedKey::Space => "Space",
            NamedKey::Enter => "Enter",
            NamedKey::Escape => "Escape",
            NamedKey::Delete => "Delete",
            NamedKey::Backspace => "Backspace",
            NamedKey::Home => "Home",
            NamedKey::End => "End",
            NamedKey::PageUp => "PageUp",
            NamedKey::PageDown => "PageDown",
            NamedKey::Insert => "Insert",
            NamedKey::F1 => "F1",
            NamedKey::F2 => "F2",
            NamedKey::F3 => "F3",
            NamedKey::F4 => "F4",
            NamedKey::F5 => "F5",
            NamedKey::F6 => "F6",
            NamedKey::F7 => "F7",
            NamedKey::F8 => "F8",
            NamedKey::F9 => "F9",
            NamedKey::F10 => "F10",
            NamedKey::F11 => "F11",
            NamedKey::F12 => "F12",
            NamedKey::MediaPlayPause => "MediaPlayPause",
            NamedKey::MediaTrackNext => "MediaNext",
            NamedKey::MediaTrackPrevious => "MediaPrev",
            NamedKey::BrowserBack => "BrowserBack",
            NamedKey::BrowserForward => "BrowserForward",
            NamedKey::Control | NamedKey::Shift | NamedKey::Alt | NamedKey::Super => return None,
            _ => "",
        };
        if !s.is_empty() {
            return Some(s.into());
        }
    }
    let code = k.code?;
    let s = match code {
        KeyCode::KeyA => "A",
        KeyCode::KeyB => "B",
        KeyCode::KeyC => "C",
        KeyCode::KeyD => "D",
        KeyCode::KeyE => "E",
        KeyCode::KeyF => "F",
        KeyCode::KeyG => "G",
        KeyCode::KeyH => "H",
        KeyCode::KeyI => "I",
        KeyCode::KeyJ => "J",
        KeyCode::KeyK => "K",
        KeyCode::KeyL => "L",
        KeyCode::KeyM => "M",
        KeyCode::KeyN => "N",
        KeyCode::KeyO => "O",
        KeyCode::KeyP => "P",
        KeyCode::KeyQ => "Q",
        KeyCode::KeyR => "R",
        KeyCode::KeyS => "S",
        KeyCode::KeyT => "T",
        KeyCode::KeyU => "U",
        KeyCode::KeyV => "V",
        KeyCode::KeyW => "W",
        KeyCode::KeyX => "X",
        KeyCode::KeyY => "Y",
        KeyCode::KeyZ => "Z",
        KeyCode::Digit0 => "0",
        KeyCode::Digit1 => "1",
        KeyCode::Digit2 => "2",
        KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4",
        KeyCode::Digit5 => "5",
        KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7",
        KeyCode::Digit8 => "8",
        KeyCode::Digit9 => "9",
        KeyCode::Comma => ",",
        KeyCode::Period => ".",
        KeyCode::Slash => "/",
        KeyCode::Equal => "=",
        KeyCode::Minus => "-",
        KeyCode::BracketLeft => "[",
        KeyCode::BracketRight => "]",
        KeyCode::Semicolon => ";",
        KeyCode::Quote => "'",
        KeyCode::Backquote => "`",
        KeyCode::Backslash => "\\",
        KeyCode::NumpadAdd => "NumAdd",
        KeyCode::NumpadSubtract => "NumSub",
        KeyCode::Numpad0 => "0",
        KeyCode::Numpad1 => "1",
        KeyCode::Numpad2 => "2",
        KeyCode::Numpad3 => "3",
        KeyCode::Numpad4 => "4",
        KeyCode::Numpad5 => "5",
        KeyCode::Numpad6 => "6",
        KeyCode::Numpad7 => "7",
        KeyCode::Numpad8 => "8",
        KeyCode::Numpad9 => "9",
        KeyCode::NumpadEnter => "Enter",
        _ => return None,
    };
    Some(s.into())
}

pub type Sequence = Vec<Chord>;

pub struct Keymap {
    pub bindings: HashMap<Command, Vec<Sequence>>,
    pending: Option<Chord>,
}

pub fn parse_sequence(s: &str) -> Option<Sequence> {
    let seq: Vec<Chord> = s.split_whitespace().filter_map(Chord::parse).collect();
    if seq.is_empty() { None } else { Some(seq) }
}

pub fn sequence_display(seq: &Sequence) -> String {
    seq.iter().map(|c| c.display()).collect::<Vec<_>>().join(" ")
}

impl Keymap {
    pub fn new(overrides: &HashMap<String, Vec<String>>) -> Keymap {
        let mut bindings = HashMap::new();
        for &c in Command::ALL {
            let keys: Vec<String> = match overrides.get(c.id()) {
                Some(v) => v.clone(),
                None => c.default_keys().iter().map(|s| s.to_string()).collect(),
            };
            let seqs: Vec<Sequence> = keys.iter().filter_map(|k| parse_sequence(k)).collect();
            bindings.insert(c, seqs);
        }
        Keymap { bindings, pending: None }
    }

    pub fn keys_for(&self, c: Command) -> Vec<String> {
        self.bindings.get(&c).map(|v| v.iter().map(sequence_display).collect()).unwrap_or_default()
    }

    pub fn first_key(&self, c: Command) -> String {
        self.keys_for(c).into_iter().next().unwrap_or_default()
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Resolve a key press given which contexts are active. Returns the command
    /// and consumes chord prefixes.
    pub fn resolve(&mut self, k: &KeyPress, image: bool, av: bool) -> Option<Command> {
        let chord = Chord::from_press(k)?;
        let active = |w: When| match w {
            When::Always => true,
            When::Image => image,
            When::Av => av,
        };
        if let Some(first) = self.pending.take() {
            for (cmd, seqs) in &self.bindings {
                if !active(cmd.when()) {
                    continue;
                }
                if seqs.iter().any(|s| s.len() == 2 && s[0] == first && s[1] == chord) {
                    return Some(*cmd);
                }
            }
            return None;
        }
        // Prefer context-specific bindings over global ones.
        let mut found: Option<Command> = None;
        let mut is_prefix = false;
        for (cmd, seqs) in &self.bindings {
            if !active(cmd.when()) {
                continue;
            }
            for s in seqs {
                if s.len() == 1 && s[0] == chord {
                    let better = match found {
                        None => true,
                        Some(f) => f.when() == When::Always && cmd.when() != When::Always,
                    };
                    if better {
                        found = Some(*cmd);
                    }
                } else if s.len() == 2 && s[0] == chord {
                    is_prefix = true;
                }
            }
        }
        if found.is_none() && is_prefix {
            self.pending = Some(chord);
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_chords() {
        let c = Chord::parse("Ctrl+Shift+P").unwrap();
        assert!(c.ctrl && c.shift && !c.alt);
        assert_eq!(c.key, "P");
        assert_eq!(Chord::parse("ctrl+,").unwrap().key, ",");
        assert_eq!(parse_sequence("Ctrl+K Ctrl+S").unwrap().len(), 2);
    }

    #[test]
    fn ids_roundtrip() {
        for &c in Command::ALL {
            assert_eq!(Command::from_id(c.id()), Some(c));
        }
    }
}
