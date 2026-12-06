//! Pure input helpers: letterboxing, coordinate normalisation, the egui key to
//! USB HID usage table, and wheel conversion. No UI or network code here.

use eframe::egui::{self, Key, Modifiers, MouseWheelUnit, Pos2, Rect, Vec2};
use mydesk_core::proto::COORD_MAX;

/// Largest rect with the video's aspect ratio that fits in `avail`, centred.
pub fn letterbox(avail: Rect, video_w: u32, video_h: u32) -> Rect {
    if video_w == 0 || video_h == 0 || avail.width() <= 0.0 || avail.height() <= 0.0 {
        return avail;
    }
    let aspect = video_w as f32 / video_h as f32;
    let mut size = Vec2::new(avail.width(), avail.width() / aspect);
    if size.y > avail.height() {
        size = Vec2::new(avail.height() * aspect, avail.height());
    }
    Rect::from_center_size(avail.center(), size)
}

/// Map a screen position inside `video` to 0..=COORD_MAX on both axes
/// (clamped, so a drag that leaves the video pins to the edge).
pub fn normalise(pos: Pos2, video: Rect) -> (u16, u16) {
    let f = |v: f32, min: f32, len: f32| -> u16 {
        if len <= 0.0 {
            return 0;
        }
        let t = ((v - min) / len).clamp(0.0, 1.0);
        (t * COORD_MAX as f32).round() as u16
    };
    (f(pos.x, video.min.x, video.width()), f(pos.y, video.min.y, video.height()))
}

/// HID keyboard modifier bitmap (same layout as a boot-protocol report byte):
/// bit 0 Ctrl, 1 Shift, 2 Alt, 3 GUI (Cmd / Win).
pub fn hid_mods(m: &Modifiers) -> u8 {
    let mut b = 0;
    if m.ctrl {
        b |= 0x01;
    }
    if m.shift {
        b |= 0x02;
    }
    if m.alt {
        b |= 0x04;
    }
    if m.mac_cmd {
        b |= 0x08;
    }
    b
}

/// USB HID usage (page 0x07, keyboard) for an egui key.
/// Shifted symbols map to the key that produces them on a US layout.
pub fn hid_usage(key: Key) -> Option<u16> {
    use Key::*;
    let u: u16 = match key {
        A => 0x04,
        B => 0x05,
        C => 0x06,
        D => 0x07,
        E => 0x08,
        F => 0x09,
        G => 0x0A,
        H => 0x0B,
        I => 0x0C,
        J => 0x0D,
        K => 0x0E,
        L => 0x0F,
        M => 0x10,
        N => 0x11,
        O => 0x12,
        P => 0x13,
        Q => 0x14,
        R => 0x15,
        S => 0x16,
        T => 0x17,
        U => 0x18,
        V => 0x19,
        W => 0x1A,
        X => 0x1B,
        Y => 0x1C,
        Z => 0x1D,
        Num1 | Exclamationmark => 0x1E,
        Num2 => 0x1F,
        Num3 => 0x20,
        Num4 => 0x21,
        Num5 => 0x22,
        Num6 => 0x23,
        Num7 => 0x24,
        Num8 => 0x25,
        Num9 => 0x26,
        Num0 => 0x27,
        Enter => 0x28,
        Escape => 0x29,
        Backspace => 0x2A,
        Tab => 0x2B,
        Space => 0x2C,
        Minus => 0x2D,
        Equals | Plus => 0x2E,
        OpenBracket | OpenCurlyBracket => 0x2F,
        CloseBracket | CloseCurlyBracket => 0x30,
        Backslash | Pipe => 0x31,
        Semicolon | Colon => 0x33,
        Quote => 0x34,
        Backtick => 0x35,
        Comma => 0x36,
        Period => 0x37,
        Slash | Questionmark => 0x38,
        CapsLock => 0x39,
        F1 => 0x3A,
        F2 => 0x3B,
        F3 => 0x3C,
        F4 => 0x3D,
        F5 => 0x3E,
        F6 => 0x3F,
        F7 => 0x40,
        F8 => 0x41,
        F9 => 0x42,
        F10 => 0x43,
        F11 => 0x44,
        F12 => 0x45,
        PrintScreen => 0x46,
        ScrollLock => 0x47,
        Pause => 0x48,
        Insert => 0x49,
        Home => 0x4A,
        PageUp => 0x4B,
        Delete => 0x4C,
        End => 0x4D,
        PageDown => 0x4E,
        ArrowRight => 0x4F,
        ArrowLeft => 0x50,
        ArrowDown => 0x51,
        ArrowUp => 0x52,
        NumLock => 0x53,
        IntlBackslash => 0x64,
        Menu => 0x65,
        Power => 0x66,
        F13 => 0x68,
        F14 => 0x69,
        F15 => 0x6A,
        F16 => 0x6B,
        F17 => 0x6C,
        F18 => 0x6D,
        F19 => 0x6E,
        F20 => 0x6F,
        F21 => 0x70,
        F22 => 0x71,
        F23 => 0x72,
        F24 => 0x73,
        Help => 0x75,
        Cut => 0x7B,
        Copy => 0x7C,
        Paste => 0x7D,
        AudioVolumeMute => 0x7F,
        AudioVolumeUp => 0x80,
        AudioVolumeDown => 0x81,
        ControlLeft => 0xE0,
        ShiftLeft => 0xE1,
        AltLeft => 0xE2,
        SuperLeft => 0xE3,
        ControlRight => 0xE4,
        ShiftRight => 0xE5,
        AltRight => 0xE6,
        SuperRight => 0xE7,
        _ => return None,
    };
    Some(u)
}

/// Keys that also produce an `egui::Event::Text`. Without Ctrl/Alt/Cmd these
/// are sent as `Input::Text` only, so the host does not type them twice.
pub fn produces_text(key: Key) -> bool {
    hid_usage(key).is_some_and(|u| (0x04..=0x27).contains(&u) || (0x2C..=0x38).contains(&u))
}

/// Should this key event go to the host as `Input::Key`?
pub fn send_as_key(key: Key, mods: &Modifiers) -> bool {
    !produces_text(key) || mods.ctrl || mods.alt || mods.mac_cmd
}

/// Converts egui wheel deltas into whole wheel notches, keeping the remainder.
/// Positive `dy` = scroll up / content moves down (egui's convention).
#[derive(Debug, Default)]
pub struct WheelAccumulator {
    rest: Vec2,
}

/// Pixels per wheel notch for smooth (touchpad) scrolling.
const POINTS_PER_NOTCH: f32 = 40.0;

impl WheelAccumulator {
    pub fn push(&mut self, unit: MouseWheelUnit, delta: Vec2) -> Option<(i16, i16)> {
        let notches = match unit {
            MouseWheelUnit::Line => delta,
            MouseWheelUnit::Point => delta / POINTS_PER_NOTCH,
            MouseWheelUnit::Page => delta * 10.0,
        };
        self.rest += notches;
        let whole = Vec2::new(self.rest.x.trunc(), self.rest.y.trunc());
        if whole == Vec2::ZERO {
            return None;
        }
        self.rest -= whole;
        let c = |v: f32| v.clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        Some((c(whole.x), c(whole.y)))
    }
}

/// Pointer button bitmask for `Input::Pointer`.
pub fn button_bit(b: egui::PointerButton) -> u8 {
    use mydesk_core::proto::buttons;
    match b {
        egui::PointerButton::Primary => buttons::LEFT,
        egui::PointerButton::Secondary => buttons::RIGHT,
        egui::PointerButton::Middle => buttons::MIDDLE,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn letterbox_portrait_in_landscape() {
        let avail = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1000.0, 500.0));
        let r = letterbox(avail, 720, 1280);
        assert!((r.height() - 500.0).abs() < 0.01);
        assert!((r.width() - 281.25).abs() < 0.01);
        assert!((r.center().x - 500.0).abs() < 0.01);
    }

    #[test]
    fn letterbox_landscape_in_portrait() {
        let avail = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(400.0, 800.0));
        let r = letterbox(avail, 1920, 1080);
        assert!((r.width() - 400.0).abs() < 0.01);
        assert!((r.height() - 225.0).abs() < 0.01);
    }

    #[test]
    fn normalise_corners_and_clamp() {
        let v = Rect::from_min_size(pos2(100.0, 50.0), egui::vec2(200.0, 400.0));
        assert_eq!(normalise(pos2(100.0, 50.0), v), (0, 0));
        assert_eq!(normalise(pos2(300.0, 450.0), v), (u16::MAX, u16::MAX));
        assert_eq!(normalise(pos2(200.0, 250.0), v), (32768, 32768));
        assert_eq!(normalise(pos2(-5.0, 9999.0), v), (0, u16::MAX));
    }

    #[test]
    fn hid_table() {
        assert_eq!(hid_usage(Key::A), Some(0x04));
        assert_eq!(hid_usage(Key::Z), Some(0x1D));
        assert_eq!(hid_usage(Key::Num0), Some(0x27));
        assert_eq!(hid_usage(Key::Enter), Some(0x28));
        assert_eq!(hid_usage(Key::ArrowUp), Some(0x52));
        assert_eq!(hid_usage(Key::F12), Some(0x45));
        assert_eq!(hid_usage(Key::Questionmark), Some(0x38));
        assert_eq!(hid_usage(Key::BrowserBack), None);
        // Every mapped usage is unique per base key (shifted aliases excepted).
        let mut seen = std::collections::HashMap::new();
        for k in Key::ALL {
            if let Some(u) = hid_usage(*k) {
                seen.entry(u).or_insert(*k);
            }
        }
        assert!(seen.len() > 100);
    }

    #[test]
    fn text_keys_vs_key_events() {
        let none = Modifiers::NONE;
        assert!(!send_as_key(Key::A, &none));
        assert!(!send_as_key(Key::Space, &none));
        assert!(send_as_key(Key::Enter, &none));
        assert!(send_as_key(Key::Backspace, &none));
        assert!(send_as_key(Key::A, &Modifiers::CTRL));
        assert_eq!(hid_mods(&Modifiers::CTRL), 1);
        assert_eq!(hid_mods(&Modifiers::SHIFT), 2);
    }

    #[test]
    fn wheel_accumulates() {
        let mut w = WheelAccumulator::default();
        assert_eq!(w.push(MouseWheelUnit::Line, egui::vec2(0.0, 1.0)), Some((0, 1)));
        assert_eq!(w.push(MouseWheelUnit::Point, egui::vec2(0.0, -20.0)), None);
        assert_eq!(w.push(MouseWheelUnit::Point, egui::vec2(0.0, -20.0)), Some((0, -1)));
    }
}
