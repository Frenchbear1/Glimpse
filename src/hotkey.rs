//! Parses hotkey strings like "Ctrl+Shift+PrintScreen" into Win32 modifier flags + virtual-key codes.

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

pub fn parse(s: &str) -> Result<(u32, u32), String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty".into());
    }
    let mut mods = 0u32;
    let mut key: Option<u32> = None;
    for part in s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let up = part.to_ascii_uppercase();
        match up.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "SHIFT" => mods |= MOD_SHIFT,
            "ALT" => mods |= MOD_ALT,
            "WIN" | "WINDOWS" | "SUPER" => mods |= MOD_WIN,
            _ => {
                if key.is_some() {
                    return Err(format!("\"{s}\" has more than one key"));
                }
                key = Some(vk_from_name(&up).ok_or_else(|| format!("Unknown key \"{part}\""))?);
            }
        }
    }
    let key = key.ok_or_else(|| format!("\"{s}\" has no key, only modifiers"))?;
    Ok((mods, key))
}

fn vk_from_name(up: &str) -> Option<u32> {
    let b = up.as_bytes();
    if b.len() == 1 {
        let c = b[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(n) = up.strip_prefix('F') {
        if let Ok(n) = n.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
        }
    }
    Some(match up {
        "PRINTSCREEN" | "PRTSC" | "PRTSCN" | "PRINT" | "SNAPSHOT" => 0x2C,
        "INSERT" | "INS" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "PAUSE" | "BREAK" => 0x13,
        "SCROLLLOCK" => 0x91,
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "`" | "BACKTICK" | "GRAVE" => 0xC0,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "ENTER" | "RETURN" => 0x0D,
        "BACKSPACE" => 0x08,
        "-" | "MINUS" => 0xBD,
        "=" | "EQUALS" | "PLUS" => 0xBB,
        "," | "COMMA" => 0xBC,
        "." | "PERIOD" => 0xBE,
        "/" | "SLASH" => 0xBF,
        ";" | "SEMICOLON" => 0xBA,
        "'" | "QUOTE" => 0xDE,
        "[" => 0xDB,
        "]" => 0xDD,
        "\\" | "BACKSLASH" => 0xDC,
        n if n.starts_with("NUM") && n.len() == 4 && n.as_bytes()[3].is_ascii_digit() => {
            0x60 + (n.as_bytes()[3] - b'0') as u32
        }
        _ => return None,
    })
}

/// Display name for a virtual-key code (inverse of the parser).
pub fn vk_name(vk: u32) -> Option<String> {
    Some(match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x2C => "PrintScreen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x13 => "Pause".into(),
        0x91 => "ScrollLock".into(),
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0xC0 => "`".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x0D => "Enter".into(),
        0x08 => "Backspace".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xBA => ";".into(),
        0xDE => "'".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xDC => "\\".into(),
        _ => return None,
    })
}

/// Canonical text for a combination, e.g. "Ctrl+Shift+PrintScreen".
pub fn format(mods: u32, vk: u32) -> Option<String> {
    let mut s = String::new();
    for (m, n) in [
        (MOD_CONTROL, "Ctrl+"),
        (MOD_ALT, "Alt+"),
        (MOD_SHIFT, "Shift+"),
        (MOD_WIN, "Win+"),
    ] {
        if mods & m != 0 {
            s.push_str(n);
        }
    }
    s.push_str(&vk_name(vk)?);
    Some(s)
}

/// Same combination written differently ("ctrl + prtsc" vs "Ctrl+PrintScreen")?
pub fn same(a: &str, b: &str) -> bool {
    matches!((parse(a), parse(b)), (Ok(x), Ok(y)) if x == y)
}

/// Well-known Windows / app shortcuts that other programs would stop receiving.
pub fn well_known(mods: u32, vk: u32) -> Option<&'static str> {
    let c = |k: u8| k as u32;
    Some(match (mods, vk) {
        (MOD_CONTROL, v) if v == c(b'C') => "Copy",
        (MOD_CONTROL, v) if v == c(b'V') => "Paste",
        (MOD_CONTROL, v) if v == c(b'X') => "Cut",
        (MOD_CONTROL, v) if v == c(b'Z') => "Undo",
        (MOD_CONTROL, v) if v == c(b'Y') => "Redo",
        (MOD_CONTROL, v) if v == c(b'A') => "Select all",
        (MOD_CONTROL, v) if v == c(b'S') => "Save",
        (MOD_CONTROL, v) if v == c(b'P') => "Print",
        (MOD_CONTROL, v) if v == c(b'F') => "Find",
        (MOD_CONTROL, v) if v == c(b'N') => "New",
        (MOD_CONTROL, v) if v == c(b'O') => "Open",
        (MOD_CONTROL, v) if v == c(b'W') => "Close tab",
        (MOD_CONTROL, v) if v == c(b'T') => "New tab",
        (MOD_ALT, 0x09) => "Switch windows",
        (MOD_ALT, 0x73) => "Close window",
        (m, v) if m == MOD_WIN | MOD_SHIFT && v == c(b'S') => "Windows Snipping Tool",
        (MOD_WIN, v) if v == c(b'L') => "Lock screen (can't be overridden)",
        (MOD_WIN, v) if v == c(b'D') => "Show desktop",
        (MOD_WIN, v) if v == c(b'E') => "File Explorer",
        (MOD_WIN, v) if v == c(b'R') => "Run",
        (MOD_WIN, v) if v == c(b'V') => "Clipboard history",
        (MOD_WIN, 0x2C) => "Windows screenshot to folder",
        (MOD_ALT, 0x2C) => "Windows copy active window",
        (0, 0x2C) => return None,
        (0, v)
            if (0x30..=0x5A).contains(&v) || v == 0x20 || v == 0x0D || v == 0x08 || v == 0x09 =>
        {
            "Typing — this key would stop working everywhere"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses() {
        assert_eq!(parse("PrintScreen").unwrap(), (0, 0x2C));
        assert_eq!(
            parse("ctrl + shift + prtsc").unwrap(),
            (MOD_CONTROL | MOD_SHIFT, 0x2C)
        );
        assert_eq!(parse("Alt+F12").unwrap(), (MOD_ALT, 0x7B));
        assert_eq!(parse("Win+S").unwrap(), (MOD_WIN, b'S' as u32));
        assert!(parse("Ctrl+Shift").is_err());
        assert!(parse("Ctrl+Banana").is_err());
    }
}
