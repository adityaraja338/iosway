// Physical keys (PC scan codes) to iOS hardware-keyboard keys (USB HID usage
// codes). Mapping by position, like KeyboardEvent.code in the browser viewer.

pub fn hid_from_scancode(scan: u32, extended: bool) -> Option<u32> {
    if extended {
        return match scan {
            0x1C => Some(40), // numpad Enter
            0x47 => Some(74), // Home
            0x49 => Some(75), // Page Up
            0x53 => Some(76), // Delete
            0x4F => Some(77), // End
            0x51 => Some(78), // Page Down
            0x4D => Some(79), // Right
            0x4B => Some(80), // Left
            0x50 => Some(81), // Down
            0x48 => Some(82), // Up
            _ => None,
        };
    }
    let code = match scan {
        0x01 => 41,                     // Escape
        0x02..=0x0B => 30 + (scan - 2), // 1..9, 0
        0x0C => 45,                     // -
        0x0D => 46,                     // =
        0x0E => 42,                     // Backspace
        0x0F => 43,                     // Tab
        0x10 => 20, // Q
        0x11 => 26, // W
        0x12 => 8,  // E
        0x13 => 21, // R
        0x14 => 23, // T
        0x15 => 28, // Y
        0x16 => 24, // U
        0x17 => 12, // I
        0x18 => 18, // O
        0x19 => 19, // P
        0x1A => 47, // [
        0x1B => 48, // ]
        0x1C => 40, // Enter
        0x1E => 4,  // A
        0x1F => 22, // S
        0x20 => 7,  // D
        0x21 => 9,  // F
        0x22 => 10, // G
        0x23 => 11, // H
        0x24 => 13, // J
        0x25 => 14, // K
        0x26 => 15, // L
        0x27 => 51, // ;
        0x28 => 52, // '
        0x29 => 53, // `
        0x2B => 49, // \
        0x2C => 29, // Z
        0x2D => 27, // X
        0x2E => 6,  // C
        0x2F => 25, // V
        0x30 => 5,  // B
        0x31 => 17, // N
        0x32 => 16, // M
        0x33 => 54, // ,
        0x34 => 55, // .
        0x35 => 56, // /
        0x39 => 44, // Space
        0x3A => 57, // Caps Lock
        _ => return None,
    };
    Some(code)
}

// winit's physical key (named after the US layout position) to the same table,
// by way of its PC scan code.
#[cfg_attr(windows, allow(dead_code))]
pub fn hid_from_winit(key: winit::keyboard::KeyCode) -> Option<u32> {
    use winit::keyboard::KeyCode as K;
    let (scan, ext) = match key {
        K::Escape => (0x01, false),
        K::Digit1 => (0x02, false),
        K::Digit2 => (0x03, false),
        K::Digit3 => (0x04, false),
        K::Digit4 => (0x05, false),
        K::Digit5 => (0x06, false),
        K::Digit6 => (0x07, false),
        K::Digit7 => (0x08, false),
        K::Digit8 => (0x09, false),
        K::Digit9 => (0x0A, false),
        K::Digit0 => (0x0B, false),
        K::Minus => (0x0C, false),
        K::Equal => (0x0D, false),
        K::Backspace => (0x0E, false),
        K::Tab => (0x0F, false),
        K::KeyQ => (0x10, false),
        K::KeyW => (0x11, false),
        K::KeyE => (0x12, false),
        K::KeyR => (0x13, false),
        K::KeyT => (0x14, false),
        K::KeyY => (0x15, false),
        K::KeyU => (0x16, false),
        K::KeyI => (0x17, false),
        K::KeyO => (0x18, false),
        K::KeyP => (0x19, false),
        K::BracketLeft => (0x1A, false),
        K::BracketRight => (0x1B, false),
        K::Enter => (0x1C, false),
        K::KeyA => (0x1E, false),
        K::KeyS => (0x1F, false),
        K::KeyD => (0x20, false),
        K::KeyF => (0x21, false),
        K::KeyG => (0x22, false),
        K::KeyH => (0x23, false),
        K::KeyJ => (0x24, false),
        K::KeyK => (0x25, false),
        K::KeyL => (0x26, false),
        K::Semicolon => (0x27, false),
        K::Quote => (0x28, false),
        K::Backquote => (0x29, false),
        K::Backslash => (0x2B, false),
        K::KeyZ => (0x2C, false),
        K::KeyX => (0x2D, false),
        K::KeyC => (0x2E, false),
        K::KeyV => (0x2F, false),
        K::KeyB => (0x30, false),
        K::KeyN => (0x31, false),
        K::KeyM => (0x32, false),
        K::Comma => (0x33, false),
        K::Period => (0x34, false),
        K::Slash => (0x35, false),
        K::Space => (0x39, false),
        K::CapsLock => (0x3A, false),
        K::NumpadEnter => (0x1C, true),
        K::Home => (0x47, true),
        K::PageUp => (0x49, true),
        K::Delete => (0x53, true),
        K::End => (0x4F, true),
        K::PageDown => (0x51, true),
        K::ArrowRight => (0x4D, true),
        K::ArrowLeft => (0x4B, true),
        K::ArrowDown => (0x50, true),
        K::ArrowUp => (0x48, true),
        _ => return None,
    };
    hid_from_scancode(scan, ext)
}

// Keys the fallback (POST /input) mode (Windows virtual-key codes) sends as key presses rather than typed text.
#[cfg(windows)]
pub fn fallback_key(vk: u16) -> Option<u32> {
    match vk {
        0x0D => Some(40), // Enter
        0x1B => Some(41), // Escape
        0x08 => Some(42), // Backspace
        0x09 => Some(43), // Tab
        0x2E => Some(76), // Delete
        0x27 => Some(79), // Right
        0x25 => Some(80), // Left
        0x28 => Some(81), // Down
        0x26 => Some(82), // Up
        _ => None,
    }
}

// The same keys by HID code, for windows that read physical keys directly.
pub fn fallback_hid(hid: u32) -> Option<u32> {
    matches!(hid, 40..=43 | 76 | 79..=82).then_some(hid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_arrows() {
        assert_eq!(hid_from_scancode(0x1E, false), Some(4)); // A
        assert_eq!(hid_from_scancode(0x2C, false), Some(29)); // Z
        assert_eq!(hid_from_scancode(0x02, false), Some(30)); // 1
        assert_eq!(hid_from_scancode(0x0B, false), Some(39)); // 0
        assert_eq!(hid_from_scancode(0x48, true), Some(82)); // Up
        assert_eq!(hid_from_scancode(0x48, false), None); // numpad 8 isn't mapped
    }

    #[test]
    fn winit_keys_match_the_scancode_table() {
        use winit::keyboard::KeyCode as K;
        assert_eq!(hid_from_winit(K::KeyA), Some(4));
        assert_eq!(hid_from_winit(K::KeyZ), hid_from_scancode(0x2C, false));
        assert_eq!(hid_from_winit(K::Digit0), hid_from_scancode(0x0B, false));
        assert_eq!(hid_from_winit(K::Enter), hid_from_scancode(0x1C, false));
        assert_eq!(hid_from_winit(K::NumpadEnter), Some(40));
        assert_eq!(hid_from_winit(K::ArrowUp), hid_from_scancode(0x48, true));
        assert_eq!(hid_from_winit(K::ArrowDown), hid_from_scancode(0x50, true));
        assert_eq!(hid_from_winit(K::ArrowLeft), hid_from_scancode(0x4B, true));
        assert_eq!(hid_from_winit(K::ArrowRight), hid_from_scancode(0x4D, true));
        assert_eq!(hid_from_winit(K::Backslash), Some(49));
        assert_eq!(hid_from_winit(K::Numpad8), None);
    }
}
