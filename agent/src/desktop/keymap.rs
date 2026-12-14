//! Physical key mapping. The browser sends `KeyboardEvent.code` (layout independent); each
//! backend turns it into its native code so the remote keyboard layout decides the character.

/// One physical key: (code, Linux evdev, Windows set-1 scancode (0xE0xx = extended),
/// Windows virtual key (used when the scancode is not usable), macOS virtual keycode).
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub code: &'static str,
    pub evdev: u16,
    pub win_scan: u16,
    pub win_vk: u16,
    pub mac: u16,
}

const fn k(code: &'static str, evdev: u16, win_scan: u16, win_vk: u16, mac: u16) -> Key {
    Key { code, evdev, win_scan, win_vk, mac }
}

const NA: u16 = 0xFFFF;

pub static KEYS: &[Key] = &[
    k("Escape", 1, 0x01, 0x1B, 0x35),
    k("Digit1", 2, 0x02, 0x31, 0x12),
    k("Digit2", 3, 0x03, 0x32, 0x13),
    k("Digit3", 4, 0x04, 0x33, 0x14),
    k("Digit4", 5, 0x05, 0x34, 0x15),
    k("Digit5", 6, 0x06, 0x35, 0x17),
    k("Digit6", 7, 0x07, 0x36, 0x16),
    k("Digit7", 8, 0x08, 0x37, 0x1A),
    k("Digit8", 9, 0x09, 0x38, 0x1C),
    k("Digit9", 10, 0x0A, 0x39, 0x19),
    k("Digit0", 11, 0x0B, 0x30, 0x1D),
    k("Minus", 12, 0x0C, 0xBD, 0x1B),
    k("Equal", 13, 0x0D, 0xBB, 0x18),
    k("Backspace", 14, 0x0E, 0x08, 0x33),
    k("Tab", 15, 0x0F, 0x09, 0x30),
    k("KeyQ", 16, 0x10, 0x51, 0x0C),
    k("KeyW", 17, 0x11, 0x57, 0x0D),
    k("KeyE", 18, 0x12, 0x45, 0x0E),
    k("KeyR", 19, 0x13, 0x52, 0x0F),
    k("KeyT", 20, 0x14, 0x54, 0x11),
    k("KeyY", 21, 0x15, 0x59, 0x10),
    k("KeyU", 22, 0x16, 0x55, 0x20),
    k("KeyI", 23, 0x17, 0x49, 0x22),
    k("KeyO", 24, 0x18, 0x4F, 0x1F),
    k("KeyP", 25, 0x19, 0x50, 0x23),
    k("BracketLeft", 26, 0x1A, 0xDB, 0x21),
    k("BracketRight", 27, 0x1B, 0xDD, 0x1E),
    k("Enter", 28, 0x1C, 0x0D, 0x24),
    k("ControlLeft", 29, 0x1D, 0xA2, 0x3B),
    k("KeyA", 30, 0x1E, 0x41, 0x00),
    k("KeyS", 31, 0x1F, 0x53, 0x01),
    k("KeyD", 32, 0x20, 0x44, 0x02),
    k("KeyF", 33, 0x21, 0x46, 0x03),
    k("KeyG", 34, 0x22, 0x47, 0x05),
    k("KeyH", 35, 0x23, 0x48, 0x04),
    k("KeyJ", 36, 0x24, 0x4A, 0x26),
    k("KeyK", 37, 0x25, 0x4B, 0x28),
    k("KeyL", 38, 0x26, 0x4C, 0x25),
    k("Semicolon", 39, 0x27, 0xBA, 0x29),
    k("Quote", 40, 0x28, 0xDE, 0x27),
    k("Backquote", 41, 0x29, 0xC0, 0x32),
    k("ShiftLeft", 42, 0x2A, 0xA0, 0x38),
    k("Backslash", 43, 0x2B, 0xDC, 0x2A),
    k("KeyZ", 44, 0x2C, 0x5A, 0x06),
    k("KeyX", 45, 0x2D, 0x58, 0x07),
    k("KeyC", 46, 0x2E, 0x43, 0x08),
    k("KeyV", 47, 0x2F, 0x56, 0x09),
    k("KeyB", 48, 0x30, 0x42, 0x0B),
    k("KeyN", 49, 0x31, 0x4E, 0x2D),
    k("KeyM", 50, 0x32, 0x4D, 0x2E),
    k("Comma", 51, 0x33, 0xBC, 0x2B),
    k("Period", 52, 0x34, 0xBE, 0x2F),
    k("Slash", 53, 0x35, 0xBF, 0x2C),
    k("ShiftRight", 54, 0x36, 0xA1, 0x3C),
    k("NumpadMultiply", 55, 0x37, 0x6A, 0x43),
    k("AltLeft", 56, 0x38, 0xA4, 0x3A),
    k("Space", 57, 0x39, 0x20, 0x31),
    k("CapsLock", 58, 0x3A, 0x14, 0x39),
    k("F1", 59, 0x3B, 0x70, 0x7A),
    k("F2", 60, 0x3C, 0x71, 0x78),
    k("F3", 61, 0x3D, 0x72, 0x63),
    k("F4", 62, 0x3E, 0x73, 0x76),
    k("F5", 63, 0x3F, 0x74, 0x60),
    k("F6", 64, 0x40, 0x75, 0x61),
    k("F7", 65, 0x41, 0x76, 0x62),
    k("F8", 66, 0x42, 0x77, 0x64),
    k("F9", 67, 0x43, 0x78, 0x65),
    k("F10", 68, 0x44, 0x79, 0x6D),
    k("NumLock", 69, 0xE045, 0x90, 0x47),
    k("ScrollLock", 70, 0x46, 0x91, NA),
    k("Numpad7", 71, 0x47, 0x67, 0x59),
    k("Numpad8", 72, 0x48, 0x68, 0x5B),
    k("Numpad9", 73, 0x49, 0x69, 0x5C),
    k("NumpadSubtract", 74, 0x4A, 0x6D, 0x4E),
    k("Numpad4", 75, 0x4B, 0x64, 0x56),
    k("Numpad5", 76, 0x4C, 0x65, 0x57),
    k("Numpad6", 77, 0x4D, 0x66, 0x58),
    k("NumpadAdd", 78, 0x4E, 0x6B, 0x45),
    k("Numpad1", 79, 0x4F, 0x61, 0x53),
    k("Numpad2", 80, 0x50, 0x62, 0x54),
    k("Numpad3", 81, 0x51, 0x63, 0x55),
    k("Numpad0", 82, 0x52, 0x60, 0x52),
    k("NumpadDecimal", 83, 0x53, 0x6E, 0x41),
    k("IntlBackslash", 86, 0x56, 0xE2, 0x0A),
    k("F11", 87, 0x57, 0x7A, 0x67),
    k("F12", 88, 0x58, 0x7B, 0x6F),
    k("IntlRo", 89, 0x73, 0xC1, 0x5E),
    k("NumpadEnter", 96, 0xE01C, 0x0D, 0x4C),
    k("ControlRight", 97, 0xE01D, 0xA3, 0x3E),
    k("NumpadDivide", 98, 0xE035, 0x6F, 0x4B),
    k("PrintScreen", 99, 0xE037, 0x2C, 0x69),
    k("AltRight", 100, 0xE038, 0xA5, 0x3D),
    k("Home", 102, 0xE047, 0x24, 0x73),
    k("ArrowUp", 103, 0xE048, 0x26, 0x7E),
    k("PageUp", 104, 0xE049, 0x21, 0x74),
    k("ArrowLeft", 105, 0xE04B, 0x25, 0x7B),
    k("ArrowRight", 106, 0xE04D, 0x27, 0x7C),
    k("End", 107, 0xE04F, 0x23, 0x77),
    k("ArrowDown", 108, 0xE050, 0x28, 0x7D),
    k("PageDown", 109, 0xE051, 0x22, 0x79),
    k("Insert", 110, 0xE052, 0x2D, 0x72),
    k("Delete", 111, 0xE053, 0x2E, 0x75),
    k("AudioVolumeMute", 113, 0, 0xAD, 0x4A),
    k("AudioVolumeDown", 114, 0, 0xAE, 0x49),
    k("AudioVolumeUp", 115, 0, 0xAF, 0x48),
    k("NumpadEqual", 117, 0x59, 0x92, 0x51),
    k("Pause", 119, 0, 0x13, NA),
    k("NumpadComma", 121, 0x7E, 0x6C, 0x5F),
    k("IntlYen", 124, 0x7D, 0xDC, 0x5D),
    k("MetaLeft", 125, 0xE05B, 0x5B, 0x37),
    k("MetaRight", 126, 0xE05C, 0x5C, 0x36),
    k("ContextMenu", 127, 0xE05D, 0x5D, 0x6E),
    k("MediaTrackNext", 163, 0, 0xB0, NA),
    k("MediaPlayPause", 164, 0, 0xB3, NA),
    k("MediaTrackPrevious", 165, 0, 0xB1, NA),
    k("MediaStop", 166, 0, 0xB2, NA),
    k("BrowserBack", 158, 0, 0xA6, NA),
    k("BrowserForward", 159, 0, 0xA7, NA),
    k("BrowserRefresh", 173, 0, 0xA8, NA),
    k("BrowserHome", 172, 0, 0xAC, NA),
    k("BrowserSearch", 217, 0, 0xAA, NA),
    k("LaunchMail", 155, 0, 0xB4, NA),
    k("F13", 183, 0x64, 0x7C, 0x69),
    k("F14", 184, 0x65, 0x7D, 0x6B),
    k("F15", 185, 0x66, 0x7E, 0x71),
    k("F16", 186, 0x67, 0x7F, 0x6A),
    k("F17", 187, 0x68, 0x80, 0x40),
    k("F18", 188, 0x69, 0x81, 0x4F),
    k("F19", 189, 0x6A, 0x82, 0x50),
    k("F20", 190, 0x6B, 0x83, 0x5A),
    k("F21", 191, 0x6C, 0x84, NA),
    k("F22", 192, 0x6D, 0x85, NA),
    k("F23", 193, 0x6E, 0x86, NA),
    k("F24", 194, 0x76, 0x87, NA),
    k("KanaMode", 93, 0x70, 0x15, 0x68),
    k("Convert", 92, 0x79, 0x1C, NA),
    k("NonConvert", 94, 0x7B, 0x1D, NA),
    k("Lang1", 122, 0xF2, 0x15, 0x68),
    k("Lang2", 123, 0xF1, 0x19, 0x66),
];

pub fn lookup(code: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.code == code)
}

pub fn is_modifier(code: &str) -> bool {
    matches!(code, "ControlLeft" | "ControlRight" | "ShiftLeft" | "ShiftRight" | "AltLeft" | "AltRight" | "MetaLeft" | "MetaRight")
}

/// Parse a combo like `Ctrl+Shift+Esc`, `Win+D`, `Alt+F4` or a single key code name.
pub fn parse_combo(s: &str) -> Result<Vec<&'static str>, String> {
    let mut out = vec![];
    for tok in s.split('+').map(|t| t.trim()).filter(|t| !t.is_empty()) {
        let code = token(tok).ok_or_else(|| format!("unknown key '{tok}' in '{s}'"))?;
        out.push(code);
    }
    if out.is_empty() {
        return Err("empty key combo".into());
    }
    Ok(out)
}

fn token(t: &str) -> Option<&'static str> {
    if let Some(k) = lookup(t) {
        return Some(k.code);
    }
    let l = t.to_lowercase();
    let named = match l.as_str() {
        "ctrl" | "control" | "lctrl" => "ControlLeft",
        "rctrl" => "ControlRight",
        "shift" | "lshift" => "ShiftLeft",
        "rshift" => "ShiftRight",
        "alt" | "option" | "opt" | "lalt" => "AltLeft",
        "altgr" | "ralt" => "AltRight",
        "win" | "meta" | "cmd" | "command" | "super" | "windows" => "MetaLeft",
        "esc" | "escape" => "Escape",
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "space" | "spacebar" => "Space",
        "backspace" | "bksp" | "bs" => "Backspace",
        "del" | "delete" => "Delete",
        "ins" | "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pgup" | "pageup" => "PageUp",
        "pgdn" | "pagedown" => "PageDown",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "prtsc" | "printscreen" | "print" | "prtscn" => "PrintScreen",
        "pause" | "break" => "Pause",
        "menu" | "apps" | "contextmenu" => "ContextMenu",
        "capslock" | "caps" => "CapsLock",
        "numlock" => "NumLock",
        "scrolllock" => "ScrollLock",
        "volumeup" | "volup" => "AudioVolumeUp",
        "volumedown" | "voldown" => "AudioVolumeDown",
        "mute" | "volumemute" => "AudioVolumeMute",
        "playpause" | "play" => "MediaPlayPause",
        "next" | "nexttrack" => "MediaTrackNext",
        "prev" | "previous" | "prevtrack" => "MediaTrackPrevious",
        "stop" => "MediaStop",
        "-" | "minus" => "Minus",
        "=" | "equal" | "plus" => "Equal",
        "[" => "BracketLeft",
        "]" => "BracketRight",
        ";" => "Semicolon",
        "'" => "Quote",
        "`" | "grave" => "Backquote",
        "\\" => "Backslash",
        "," | "comma" => "Comma",
        "." | "period" => "Period",
        "/" | "slash" => "Slash",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named);
    }
    if l.len() == 1 {
        let c = l.chars().next()?;
        if c.is_ascii_lowercase() {
            return KEYS.iter().find(|k| k.code.len() == 4 && k.code.starts_with("Key") && k.code.ends_with(c.to_ascii_uppercase())).map(|k| k.code);
        }
        if c.is_ascii_digit() {
            return KEYS.iter().find(|k| k.code.len() == 6 && k.code.starts_with("Digit") && k.code.ends_with(c)).map(|k| k.code);
        }
    }
    if let Some(n) = l.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=24).contains(&n) {
            return KEYS.iter().find(|k| k.code.eq_ignore_ascii_case(&format!("F{n}"))).map(|k| k.code);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combos() {
        assert_eq!(parse_combo("Ctrl+Shift+Esc").unwrap(), vec!["ControlLeft", "ShiftLeft", "Escape"]);
        assert_eq!(parse_combo("Win+D").unwrap(), vec!["MetaLeft", "KeyD"]);
        assert_eq!(parse_combo("alt+f4").unwrap(), vec!["AltLeft", "F4"]);
        assert_eq!(parse_combo("MediaPlayPause").unwrap(), vec!["MediaPlayPause"]);
        assert_eq!(parse_combo("Ctrl+1").unwrap(), vec!["ControlLeft", "Digit1"]);
        assert!(parse_combo("Ctrl+Banana").is_err());
    }
    #[test]
    fn table_is_unique() {
        let mut s = std::collections::HashSet::new();
        for k in KEYS {
            assert!(s.insert(k.code), "duplicate {}", k.code);
        }
        // Non-extended scancodes equal evdev codes for the main block
        assert_eq!(lookup("KeyA").unwrap().evdev, lookup("KeyA").unwrap().win_scan);
    }
}
