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
}
