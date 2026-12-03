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
