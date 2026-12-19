//! Key names from the `key` tool ("Enter", "ctrl+a", "Backspace Backspace")
//! to DevTools `Input.dispatchKeyEvent` parameters.

use serde_json::{Value, json};

pub const ALT: i64 = 1;
pub const CTRL: i64 = 2;
pub const META: i64 = 4;
pub const SHIFT: i64 = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct KeyDef {
    pub key: String,
    pub code: String,
    pub key_code: i64,
    /// Text the key produces, if any (printable keys, Enter).
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chord {
    pub modifiers: i64,
    pub key: KeyDef,
}

fn named(name: &str) -> Option<KeyDef> {
    let (key, code, kc, text): (&str, &str, i64, Option<&str>) =
        match name.to_ascii_lowercase().as_str() {
            "enter" | "return" => ("Enter", "Enter", 13, Some("\r")),
            "tab" => ("Tab", "Tab", 9, None),
            "escape" | "esc" => ("Escape", "Escape", 27, None),
            "backspace" => ("Backspace", "Backspace", 8, None),
            "delete" | "del" => ("Delete", "Delete", 46, None),
            "space" | " " => (" ", "Space", 32, Some(" ")),
            "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, None),
            "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, None),
            "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, None),
            "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, None),
            "home" => ("Home", "Home", 36, None),
            "end" => ("End", "End", 35, None),
            "pageup" => ("PageUp", "PageUp", 33, None),
            "pagedown" => ("PageDown", "PageDown", 34, None),
            "insert" => ("Insert", "Insert", 45, None),
            _ => {
                let lower = name.to_ascii_lowercase();
                if let Some(n) = lower
                    .strip_prefix('f')
                    .and_then(|n| n.parse::<i64>().ok())
                    .filter(|n| (1..=12).contains(n))
                {
                    return Some(KeyDef {
                        key: format!("F{n}"),
                        code: format!("F{n}"),
                        key_code: 111 + n,
                        text: None,
                    });
                }
                return None;
            }
        };
    Some(KeyDef {
        key: key.into(),
        code: code.into(),
        key_code: kc,
        text: text.map(str::to_string),
    })
}

fn printable(c: char) -> KeyDef {
    let upper = c.to_ascii_uppercase();
    let (code, kc) = if c.is_ascii_alphabetic() {
        (format!("Key{upper}"), upper as i64)
    } else if c.is_ascii_digit() {
        (format!("Digit{c}"), c as i64)
    } else {
        (String::new(), 0)
    };
    KeyDef {
        key: c.to_string(),
        code,
        key_code: kc,
        text: Some(c.to_string()),
    }
}

fn modifier(name: &str) -> Option<i64> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(CTRL),
        "shift" => Some(SHIFT),
        "alt" | "option" => Some(ALT),
        "meta" | "cmd" | "command" | "super" | "win" | "windows" => Some(META),
        _ => None,
    }
}

/// "ctrl+shift" → modifier bits (for click `modifiers`).
pub fn parse_modifiers(s: &str) -> Result<i64, String> {
    s.split('+')
        .filter(|p| !p.is_empty())
        .try_fold(0, |acc, p| {
            modifier(p.trim())
                .map(|m| acc | m)
                .ok_or_else(|| format!("Unknown modifier {p:?}"))
        })
}

fn parse_chord(token: &str) -> Result<Chord, String> {
    // "+" alone or a trailing "+" means the plus key.
    let parts: Vec<&str> = if token == "+" {
        vec!["+"]
    } else {
        token.split('+').collect()
    };
    let (last, mods) = parts.split_last().ok_or("Empty key")?;
    let mut bits = 0;
    for m in mods {
        bits |= modifier(m).ok_or_else(|| format!("Unknown modifier {m:?} in {token:?}"))?;
    }
    let key = named(last)
        .or_else(|| {
            let mut chars = last.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(printable(c)),
                _ => None,
            }
        })
        .ok_or_else(|| format!("Unknown key {last:?}"))?;
    Ok(Chord {
        modifiers: bits,
        key,
    })
}

/// A space-separated sequence of keys or chords.
pub fn parse_sequence(text: &str) -> Result<Vec<Chord>, String> {
    let text = text.trim();
    if text == " " || text.eq_ignore_ascii_case("space") {
        return Ok(vec![parse_chord("space")?]);
    }
    text.split_whitespace().map(parse_chord).collect()
}

/// keyDown/keyUp parameter pairs for one chord.
pub fn events(chord: &Chord) -> (Value, Value) {
    let k = &chord.key;
    // With Ctrl/Alt/Meta held, keys are shortcuts and produce no text.
    let text = if chord.modifiers & (CTRL | ALT | META) == 0 {
        k.text.clone()
    } else {
        None
    };
    let mut down = json!({
        "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
        "modifiers": chord.modifiers,
        "key": k.key,
        "code": k.code,
        "windowsVirtualKeyCode": k.key_code,
        "nativeVirtualKeyCode": k.key_code,
    });
    if let Some(t) = &text {
        down["text"] = json!(t);
        down["unmodifiedText"] = json!(t);
    }
    let up = json!({
        "type": "keyUp",
        "modifiers": chord.modifiers,
        "key": k.key,
        "code": k.code,
        "windowsVirtualKeyCode": k.key_code,
        "nativeVirtualKeyCode": k.key_code,
    });
    (down, up)
}

/// Whether the sequence presses Enter (possibly with modifiers): the key that
/// sends forms and chat messages.
pub fn presses_enter(seq: &[Chord]) -> bool {
    seq.iter().any(|c| c.key.key == "Enter")
}

/// Enter or Space: the keys that activate a focused button, link or checkbox.
pub fn activates(c: &Chord) -> bool {
    c.key.key == "Enter" || c.key.key == " "
}

/// Keys that move focus (or a selection) to another element before a later
/// key acts on it.
pub fn moves_focus(c: &Chord) -> bool {
    matches!(
        c.key.key.as_str(),
        "Tab" | "Home" | "End" | "PageUp" | "PageDown"
    ) || c.key.key.starts_with("Arrow")
}

/// Keys that only move around the page: Tab, arrows, Home/End, PageUp/Down
/// and Escape, at most with Shift.
pub fn navigation(c: &Chord) -> bool {
    c.modifiers & !SHIFT == 0 && (moves_focus(c) || c.key.key == "Escape")
}

/// Navigation keys that also change a focused select, radio group, slider
/// or number field: arrows, Home/End and the Page keys.
pub fn changes_value(c: &Chord) -> bool {
    navigation(c) && moves_focus(c) && c.key.key != "Tab"
}

/// Alt+key triggers a page's access keys.
pub fn access_key(c: &Chord) -> bool {
    c.modifiers & ALT != 0 && c.key.text.as_deref().is_some_and(|t| t != "\r")
}

/// Whether the chord puts characters into the focused field: a printable
/// key, Space or a paste.
pub fn chord_enters_text(c: &Chord) -> bool {
    let k = c.key.key.as_str();
    if c.modifiers & (CTRL | META) != 0 {
        k.eq_ignore_ascii_case("v")
    } else if c.modifiers & SHIFT != 0 && k == "Insert" {
        true
    } else {
        c.modifiers & ALT == 0 && c.key.text.as_deref().is_some_and(|t| t != "\r")
    }
}

/// Keys that only edit the focused field's text: characters, Backspace,
/// Delete, and select-all, clipboard and undo shortcuts.
pub fn edits_text(c: &Chord) -> bool {
    let k = c.key.key.as_str();
    if c.modifiers & ALT != 0 {
        return false;
    }
    if matches!(k, "Backspace" | "Delete") {
        return true;
    }
    if c.modifiers & (CTRL | META) != 0 {
        return ["a", "c", "v", "x", "z", "y"]
            .iter()
            .any(|s| k.eq_ignore_ascii_case(s));
    }
    c.key.text.as_deref().is_some_and(|t| t != "\r")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys() {
        let s = parse_sequence("ctrl+a").unwrap();
        assert_eq!(s[0].modifiers, CTRL);
        assert_eq!(s[0].key.code, "KeyA");
        let s = parse_sequence("Backspace Backspace").unwrap();
        assert_eq!(s.len(), 2);
        assert!(presses_enter(&parse_sequence("Enter").unwrap()));
        assert!(presses_enter(&parse_sequence("ctrl+Enter").unwrap()));
        assert_eq!(parse_sequence("F5").unwrap()[0].key.key_code, 116);
        assert!(parse_sequence("hyper+x").is_err());
        assert_eq!(parse_modifiers("ctrl+shift").unwrap(), CTRL | SHIFT);
        let (down, _) = events(&parse_sequence("ctrl+c").unwrap()[0]);
        assert_eq!(down["type"], "rawKeyDown");
        let (down, _) = events(&parse_sequence("Enter").unwrap()[0]);
        assert_eq!(down["text"], "\r");
    }

    #[test]
    fn detects_text_entry() {
        let t = |s: &str| parse_sequence(s).unwrap().iter().any(chord_enters_text);
        assert!(t("a"));
        assert!(t("shift+1"));
        assert!(t("Space"));
        assert!(t("ctrl+v"));
        assert!(t("shift+Insert"));
        assert!(!t("Enter"));
        assert!(!t("Tab Backspace ctrl+a"));
        assert!(access_key(&parse_sequence("alt+s").unwrap()[0]));
        assert!(!access_key(&parse_sequence("alt+Enter").unwrap()[0]));
        let e = |s: &str| parse_sequence(s).unwrap().iter().all(edits_text);
        assert!(e("h i Space Backspace Delete ctrl+a ctrl+v"));
        assert!(!e("Escape"));
        assert!(!e("Enter"));
        assert!(!e("ctrl+k"));
        assert!(!e("Down"));
    }

    #[test]
    fn classifies_navigation() {
        let one = |s: &str| parse_sequence(s).unwrap().remove(0);
        for k in ["Home", "End", "PageUp", "PageDown", "Tab", "Down"] {
            assert!(moves_focus(&one(k)), "{k}");
        }
        assert!(navigation(&one("shift+Tab")));
        assert!(navigation(&one("Escape")));
        assert!(!navigation(&one("Delete")));
        assert!(!navigation(&one("e")));
        assert!(!navigation(&one("ctrl+End")));
        assert!(!navigation(&one("Enter")));
        assert!(changes_value(&one("Down")));
        assert!(changes_value(&one("shift+End")));
        assert!(!changes_value(&one("Tab")));
        assert!(!changes_value(&one("Escape")));
        assert!(!changes_value(&one("ctrl+Down")));
    }
}
