//! What Chromium is called with to press, move and write in a page as a person would.

use serde_json::{Value, json};

use super::elements::Spot;

/// A method of Chromium with its parameters.
pub type Call = (&'static str, Value);

const MOUSE: &str = "Input.dispatchMouseEvent";
const KEY: &str = "Input.dispatchKeyEvent";
const SHIFT: u32 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl MouseButton {
    const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }

    const fn mask(self) -> u32 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

/// The keys that an agent holds while it clicks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldKeys {
    pub alt: bool,
    pub control: bool,
    pub meta: bool,
    pub shift: bool,
}

impl HeldKeys {
    fn mask(self) -> u32 {
        let keys = [
            (self.alt, 1),
            (self.control, 2),
            (self.meta, 4),
            (self.shift, SHIFT),
        ];
        keys.iter()
            .filter(|(held, _)| *held)
            .map(|(_, mask)| mask)
            .sum()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Click {
    pub button: MouseButton,
    pub is_double: bool,
    pub held: HeldKeys,
}

impl Click {
    pub fn at(self, Spot { x, y }: Spot) -> Vec<Call> {
        let modifiers = self.held.mask();
        let moved = json!({ "type": "mouseMoved", "x": x, "y": y, "button": "none", "modifiers": modifiers });
        let mut calls = vec![(MOUSE, moved)];
        for count in 1..=if self.is_double { 2 } else { 1 } {
            for (kind, buttons) in [("mousePressed", self.button.mask()), ("mouseReleased", 0)] {
                let params = json!({
                    "type": kind, "x": x, "y": y, "button": self.button.name(), "buttons": buttons,
                    "clickCount": count, "modifiers": modifiers,
                });
                calls.push((MOUSE, params));
            }
        }
        calls
    }
}

pub fn hover(Spot { x, y }: Spot) -> Vec<Call> {
    let moved = json!({ "type": "mouseMoved", "x": x, "y": y, "button": "none" });
    vec![(MOUSE, moved)]
}

pub fn drag(from: Spot, to: Spot) -> Vec<Call> {
    let between = Spot {
        x: (from.x + to.x) / 2.,
        y: (from.y + to.y) / 2.,
    };
    let mut calls = hover(from);
    calls.push((
        MOUSE,
        json!({
            "type": "mousePressed", "x": from.x, "y": from.y, "button": "left", "buttons": 1, "clickCount": 1,
        }),
    ));
    calls.extend([between, to].map(|Spot { x, y }| {
        let moved = json!({ "type": "mouseMoved", "x": x, "y": y, "button": "left", "buttons": 1 });
        (MOUSE, moved)
    }));
    calls.push((
        MOUSE,
        json!({
            "type": "mouseReleased", "x": to.x, "y": to.y, "button": "left", "buttons": 0, "clickCount": 1,
        }),
    ));
    calls
}

/// A positive number shows what is further down or right.
pub fn scroll(Spot { x, y }: Spot, across: f64, down: f64) -> Vec<Call> {
    let wheel = json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": across, "deltaY": down });
    vec![(MOUSE, wheel)]
}

/// The number that Windows has for a key, what a keyboard from the United States calls it, and what it writes there.
struct Pressed {
    number: u32,
    code: String,
    key: String,
    shift: bool,
}

/// The keys with a character, without and with Shift.
const SIGNS: [(char, char, u32, &str); 21] = [
    ('1', '!', 0x31, "Digit1"),
    ('2', '@', 0x32, "Digit2"),
    ('3', '#', 0x33, "Digit3"),
    ('4', '$', 0x34, "Digit4"),
    ('5', '%', 0x35, "Digit5"),
    ('6', '^', 0x36, "Digit6"),
    ('7', '&', 0x37, "Digit7"),
    ('8', '*', 0x38, "Digit8"),
    ('9', '(', 0x39, "Digit9"),
    ('0', ')', 0x30, "Digit0"),
    (';', ':', 0xBA, "Semicolon"),
    ('=', '+', 0xBB, "Equal"),
    (',', '<', 0xBC, "Comma"),
    ('-', '_', 0xBD, "Minus"),
    ('.', '>', 0xBE, "Period"),
    ('/', '?', 0xBF, "Slash"),
    ('`', '~', 0xC0, "Backquote"),
    ('[', '{', 0xDB, "BracketLeft"),
    ('\\', '|', 0xDC, "Backslash"),
    (']', '}', 0xDD, "BracketRight"),
    ('\'', '"', 0xDE, "Quote"),
];

/// The key that apps on this system use for their commands.
const MAIN: (u32, &str, &str) = if cfg!(target_os = "macos") {
    (0x5B, "MetaLeft", "Meta")
} else {
    (0x11, "ControlLeft", "Control")
};

/// The names that Electron takes for the other keys.
const NAMED: [(&str, u32, &str, &str); 66] = [
    ("backspace", 0x08, "Backspace", "Backspace"),
    ("tab", 0x09, "Tab", "Tab"),
    ("enter", 0x0D, "Enter", "Enter"),
    ("return", 0x0D, "Enter", "Enter"),
    ("shift", 0x10, "ShiftLeft", "Shift"),
    ("control", 0x11, "ControlLeft", "Control"),
    ("ctrl", 0x11, "ControlLeft", "Control"),
    ("alt", 0x12, "AltLeft", "Alt"),
    ("option", 0x12, "AltLeft", "Alt"),
    ("altgr", 0xE1, "AltRight", "AltGraph"),
    ("cmdorctrl", MAIN.0, MAIN.1, MAIN.2),
    ("commandorcontrol", MAIN.0, MAIN.1, MAIN.2),
    ("capslock", 0x14, "CapsLock", "CapsLock"),
    ("esc", 0x1B, "Escape", "Escape"),
    ("escape", 0x1B, "Escape", "Escape"),
    ("space", 0x20, "Space", " "),
    ("pageup", 0x21, "PageUp", "PageUp"),
    ("pagedown", 0x22, "PageDown", "PageDown"),
    ("end", 0x23, "End", "End"),
    ("home", 0x24, "Home", "Home"),
    ("arrowleft", 0x25, "ArrowLeft", "ArrowLeft"),
    ("left", 0x25, "ArrowLeft", "ArrowLeft"),
    ("arrowup", 0x26, "ArrowUp", "ArrowUp"),
    ("up", 0x26, "ArrowUp", "ArrowUp"),
    ("arrowright", 0x27, "ArrowRight", "ArrowRight"),
    ("right", 0x27, "ArrowRight", "ArrowRight"),
    ("arrowdown", 0x28, "ArrowDown", "ArrowDown"),
    ("down", 0x28, "ArrowDown", "ArrowDown"),
    ("printscreen", 0x2C, "PrintScreen", "PrintScreen"),
    ("insert", 0x2D, "Insert", "Insert"),
    ("delete", 0x2E, "Delete", "Delete"),
    ("cmd", 0x5B, "MetaLeft", "Meta"),
    ("command", 0x5B, "MetaLeft", "Meta"),
    ("meta", 0x5B, "MetaLeft", "Meta"),
    ("super", 0x5B, "MetaLeft", "Meta"),
    ("num0", 0x60, "Numpad0", "0"),
    ("num1", 0x61, "Numpad1", "1"),
    ("num2", 0x62, "Numpad2", "2"),
    ("num3", 0x63, "Numpad3", "3"),
    ("num4", 0x64, "Numpad4", "4"),
    ("num5", 0x65, "Numpad5", "5"),
    ("num6", 0x66, "Numpad6", "6"),
    ("num7", 0x67, "Numpad7", "7"),
    ("num8", 0x68, "Numpad8", "8"),
    ("num9", 0x69, "Numpad9", "9"),
    ("nummult", 0x6A, "NumpadMultiply", "*"),
    ("numadd", 0x6B, "NumpadAdd", "+"),
    ("numsub", 0x6D, "NumpadSubtract", "-"),
    ("numdec", 0x6E, "NumpadDecimal", "."),
    ("numdiv", 0x6F, "NumpadDivide", "/"),
    ("plus", 0xBB, "Equal", "+"),
    ("numlock", 0x90, "NumLock", "NumLock"),
    ("scrolllock", 0x91, "ScrollLock", "ScrollLock"),
    ("volumemute", 0xAD, "AudioVolumeMute", "AudioVolumeMute"),
    ("volumedown", 0xAE, "AudioVolumeDown", "AudioVolumeDown"),
    ("volumeup", 0xAF, "AudioVolumeUp", "AudioVolumeUp"),
    ("medianexttrack", 0xB0, "MediaTrackNext", "MediaTrackNext"),
    (
        "mediaprevioustrack",
        0xB1,
        "MediaTrackPrevious",
        "MediaTrackPrevious",
    ),
    ("mediastop", 0xB2, "MediaStop", "MediaStop"),
    ("mediaplaypause", 0xB3, "MediaPlayPause", "MediaPlayPause"),
    ("\u{8}", 0x08, "Backspace", "Backspace"),
    ("\t", 0x09, "Tab", "Tab"),
    ("\r", 0x0D, "Enter", "Enter"),
    ("\u{1b}", 0x1B, "Escape", "Escape"),
    ("\u{7f}", 0x2E, "Delete", "Delete"),
    (" ", 0x20, "Space", " "),
];

impl Pressed {
    /// One that nobody knows does nothing but reach the page.
    fn new(name: &str) -> Self {
        let small = name.to_ascii_lowercase();
        let mut letters = small.chars();
        let one = letters.next().filter(|_| letters.next().is_none());
        if let Some(letter) = one.filter(char::is_ascii_lowercase) {
            let large = letter.to_ascii_uppercase();
            // A large letter goes down without Shift, but writes a large one.
            return Self {
                number: large.into(),
                code: format!("Key{large}"),
                key: letter.into(),
                shift: false,
            };
        }
        let sign = SIGNS
            .iter()
            .find(|sign| Some(sign.0) == one || Some(sign.1) == one);
        if let (Some(&(_, above, number, code)), Some(one)) = (sign, one) {
            return Self {
                number,
                code: code.into(),
                key: one.into(),
                shift: above == one,
            };
        }
        let digits = small.strip_prefix('f').and_then(|rest| rest.parse().ok());
        if let Some(digits @ 1..=24_u32) = digits.filter(|digits| small == format!("f{digits}")) {
            let name = format!("F{digits}");
            return Self {
                number: 0x6F + digits,
                code: name.clone(),
                key: name,
                shift: false,
            };
        }
        let named = NAMED.iter().find(|named| named.0 == small);
        let (_, number, code, key) = named.copied().unwrap_or(("", 0, "", ""));
        Self {
            number,
            code: code.into(),
            key: key.into(),
            shift: small == "plus",
        }
    }
}

/// As in Paseo, only a key with a character writes it. So Enter goes to the page, but begins no line and sends no form.
pub fn press(key: &str) -> Vec<Call> {
    let Pressed {
        number,
        code,
        key: name,
        shift,
    } = Pressed::new(key);
    let modifiers = if shift { SHIFT } else { 0 };
    let event = |kind: &str| {
        let key = json!({
            "type": kind, "windowsVirtualKeyCode": number, "code": code, "key": name, "modifiers": modifiers,
        });
        (KEY, key)
    };
    let letter = match key {
        "Space" => Some(" "),
        key if key.encode_utf16().count() == 1 => Some(key),
        _ => None,
    };
    let mut calls = vec![event("rawKeyDown")];
    if let Some(letter) = letter {
        let (method, mut params) = event("char");
        params["text"] = letter.into();
        params["unmodifiedText"] = letter.into();
        calls.push((method, params));
    }
    calls.push(event("keyUp"));
    calls
}

/// Writes in what has the keyboard on the page.
pub fn write(text: &str) -> Vec<Call> {
    vec![("Input.insertText", json!({ "text": text }))]
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Spot = Spot { x: 10., y: 20. };

    fn kinds(calls: &[Call]) -> Vec<String> {
        let kind = |(_, params): &Call| {
            let count = params.get("clickCount").map(Value::to_string);
            format!(
                "{} {}",
                params["type"].as_str().unwrap(),
                count.unwrap_or_default()
            )
        };
        calls
            .iter()
            .map(|call| kind(call).trim().to_owned())
            .collect()
    }

    #[test]
    fn a_double_click_is_two_clicks() {
        let one = ["mouseMoved", "mousePressed 1", "mouseReleased 1"];
        assert_eq!(kinds(&Click::default().at(HERE)), one);
        let click = Click {
            button: MouseButton::Right,
            is_double: true,
            held: HeldKeys {
                control: true,
                shift: true,
                ..HeldKeys::default()
            },
        };
        let calls = click.at(HERE);
        let more = ["mousePressed 2", "mouseReleased 2"];
        assert_eq!(kinds(&calls), [&one[..], &more[..]].concat());
        let wanted = json!({
            "type": "mousePressed", "x": 10., "y": 20., "button": "right", "buttons": 2, "clickCount": 1,
            "modifiers": 10,
        });
        assert_eq!(calls[1].1, wanted);
    }

    #[test]
    fn something_is_dragged_over_the_middle() {
        let calls = drag(HERE, Spot { x: 30., y: 0. });
        let all = [
            "mouseMoved",
            "mousePressed 1",
            "mouseMoved",
            "mouseMoved",
            "mouseReleased 1",
        ];
        assert_eq!(kinds(&calls), all);
        assert_eq!(
            (&calls[2].1["x"], &calls[2].1["y"]),
            (&json!(20.), &json!(10.))
        );
    }

    #[test]
    fn only_a_key_with_a_character_writes() {
        let of = |key: &str| {
            let calls = press(key);
            let down = &calls[0].1;
            let text = calls.iter().find_map(|(_, params)| params.get("text"));
            (
                down["windowsVirtualKeyCode"].as_u64().unwrap(),
                down["code"].as_str().unwrap().to_owned(),
                down["key"].as_str().unwrap().to_owned(),
                down["modifiers"].as_u64().unwrap(),
                text.map(|text| text.as_str().unwrap().to_owned()),
            )
        };
        let key = |number, code: &str, key: &str, held, text: Option<&str>| {
            (
                number,
                code.to_owned(),
                key.to_owned(),
                held,
                text.map(str::to_owned),
            )
        };
        assert_eq!(of("Enter"), key(0x0D, "Enter", "Enter", 0, None));
        assert_eq!(
            of("ArrowDown"),
            key(0x28, "ArrowDown", "ArrowDown", 0, None)
        );
        assert_eq!(of("Space"), key(0x20, "Space", " ", 0, Some(" ")));
        assert_eq!(of("space"), key(0x20, "Space", " ", 0, None));
        assert_eq!(of("a"), key(0x41, "KeyA", "a", 0, Some("a")));
        assert_eq!(of("A"), key(0x41, "KeyA", "a", 0, Some("A")));
        assert_eq!(of("?"), key(0xBF, "Slash", "?", 8, Some("?")));
        assert_eq!(of("7"), key(0x37, "Digit7", "7", 0, Some("7")));
        assert_eq!(of("F12"), key(0x7B, "F12", "F12", 0, None));
        assert_eq!(of("ä"), key(0, "", "", 0, Some("ä")));
        assert_eq!(of("Control+A"), key(0, "", "", 0, None));
    }
}
