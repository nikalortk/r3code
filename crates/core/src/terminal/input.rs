//! What a terminal's program reads when keys are pressed, text is pasted or the pointer moves.

use alacritty_terminal::term::TermMode;

/// The keys that are held while another one is pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

impl Held {
    /// As xterm counts them, or `None` when nothing is held.
    fn code(self) -> Option<u8> {
        let code = u8::from(self.shift) | u8::from(self.alt) << 1 | u8::from(self.control) << 2;
        (code > 0).then_some(code + 1)
    }
}

/// What a key sends. `None` when it only writes text, or when it means nothing.
///
/// `key` is the key's name, and `text` is what it would write.
pub fn key(key: &str, text: Option<&str>, held: Held, mode: TermMode) -> Option<String> {
    let alt = if held.alt { "\x1b" } else { "" };
    let plain = |sent: &str| Some(format!("{alt}{sent}"));
    // Programs can ask for other codes from keys that move the cursor.
    let cursor = |end: char| match held.code() {
        Some(code) => Some(format!("\x1b[1;{code}{end}")),
        None if mode.contains(TermMode::APP_CURSOR) => Some(format!("\x1bO{end}")),
        None => Some(format!("\x1b[{end}")),
    };
    let numbered = |number: u8| match held.code() {
        Some(code) => Some(format!("\x1b[{number};{code}~")),
        None => Some(format!("\x1b[{number}~")),
    };
    let function = |end: char| match held.code() {
        Some(code) => Some(format!("\x1b[1;{code}{end}")),
        None => Some(format!("\x1bO{end}")),
    };
    match key {
        "enter" => plain("\r"),
        "escape" => plain("\x1b"),
        "backspace" if held.control => plain("\x08"),
        "backspace" => plain("\x7f"),
        "tab" if held.shift => plain("\x1b[Z"),
        "tab" => plain("\t"),
        "space" if held.control => plain("\0"),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => numbered(2),
        "delete" => numbered(3),
        "pageup" => numbered(5),
        "pagedown" => numbered(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => numbered(15),
        "f6" => numbered(17),
        "f7" => numbered(18),
        "f8" => numbered(19),
        "f9" => numbered(20),
        "f10" => numbered(21),
        "f11" => numbered(23),
        "f12" => numbered(24),
        _ if held.control => plain(&control(key)?.to_string()),
        _ if held.alt => plain(text.filter(|text| !text.is_empty())?),
        _ => None,
    }
}

/// The control character of a key, such as the one of Ctrl+C.
fn control(key: &str) -> Option<char> {
    let mut characters = key.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else { return None };
    let code = match character.to_ascii_lowercase() {
        letter @ 'a'..='z' => letter as u8 & 0x1f,
        '@' | '2' | '`' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' | '-' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    };
    Some(char::from(code))
}

/// Text from the clipboard. Programs that want to know get told that it was pasted.
pub fn paste(text: &str, mode: TermMode) -> String {
    const START: &str = "\x1b[200~";
    const END: &str = "\x1b[201~";
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Nothing in it may end it early, and run as a command then.
        let text: String = text.chars().filter(|character| *character != '\x1b').collect();
        return format!("{START}{}{END}", text.replace("\r\n", "\n"));
    }
    text.replace("\r\n", "\r").replace('\n', "\r")
}

/// Keys that scroll a program which has no history of its own.
pub fn scroll(rows: i32, mode: TermMode) -> String {
    let end = if rows < 0 { 'A' } else { 'B' };
    let start = if mode.contains(TermMode::APP_CURSOR) { "\x1bO" } else { "\x1b[" };
    format!("{start}{end}").repeat(rows.unsigned_abs() as usize)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Press(Button),
    Release(Button),
    /// With the button that is held, if one is.
    Move(Option<Button>),
}

/// What the pointer does in a program that wants to know. `None` if it does not want to know this.
pub fn pointer(pointer: Pointer, (column, row): (usize, usize), held: Held, mode: TermMode) -> Option<String> {
    let number = |button| match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    let is_wanted = match pointer {
        Pointer::Press(_) | Pointer::Release(_) => mode.intersects(TermMode::MOUSE_MODE),
        Pointer::Move(Some(_)) => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
        Pointer::Move(None) => mode.contains(TermMode::MOUSE_MOTION),
    };
    if !is_wanted {
        return None;
    }
    let code = match pointer {
        Pointer::Press(button) | Pointer::Release(button) => number(button),
        Pointer::Move(button) => button.map_or(3, number) + 32,
    };
    let held = u32::from(held.shift) << 2 | u32::from(held.alt) << 3 | u32::from(held.control) << 4;
    let is_release = matches!(pointer, Pointer::Release(_));
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if is_release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{};{}{end}", code + held, column + 1, row + 1));
    }
    // The older codes don't say which button was released, and only reach so far.
    let code = if is_release { 3 } else { code } + held;
    let furthest = if mode.contains(TermMode::UTF8_MOUSE) { 2015 } else { 95 };
    let place = |place: usize| char::from_u32(place as u32 + 33).filter(|_| place < furthest);
    Some(format!("\x1b[M{}{}{}", char::from_u32(code + 32)?, place(column)?, place(row)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Held = Held { shift: false, alt: false, control: false };
    const SHIFT: Held = Held { shift: true, ..NONE };
    const ALT: Held = Held { alt: true, ..NONE };
    const CONTROL: Held = Held { control: true, ..NONE };

    fn sent(name: &str, text: Option<&str>, held: Held) -> Option<String> {
        key(name, text, held, TermMode::default())
    }

    #[test]
    fn keys_send_what_xterm_s_do() {
        for (name, held, expected) in [
            ("enter", NONE, "\r"),
            ("enter", ALT, "\x1b\r"),
            ("backspace", NONE, "\x7f"),
            ("backspace", CONTROL, "\x08"),
            ("tab", SHIFT, "\x1b[Z"),
            ("escape", NONE, "\x1b"),
            ("up", NONE, "\x1b[A"),
            ("left", CONTROL, "\x1b[1;5D"),
            ("end", SHIFT, "\x1b[1;2F"),
            ("delete", NONE, "\x1b[3~"),
            ("pageup", ALT, "\x1b[5;3~"),
            ("f1", NONE, "\x1bOP"),
            ("f5", CONTROL, "\x1b[15;5~"),
            ("c", CONTROL, "\x03"),
            ("[", CONTROL, "\x1b"),
            ("space", CONTROL, "\0"),
            ("d", Held { alt: true, ..CONTROL }, "\x1b\x04"),
        ] {
            assert_eq!(sent(name, None, held).as_deref(), Some(expected), "{name} with {held:?}");
        }
        assert_eq!(key("up", None, NONE, TermMode::APP_CURSOR).as_deref(), Some("\x1bOA"));
        assert_eq!(key("up", None, CONTROL, TermMode::APP_CURSOR).as_deref(), Some("\x1b[1;5A"));
    }

    #[test]
    fn text_is_left_to_whoever_writes_it() {
        assert_eq!(sent("a", Some("a"), NONE), None);
        assert_eq!(sent("a", Some("A"), SHIFT), None);
        assert_eq!(sent("b", Some("b"), ALT).as_deref(), Some("\x1bb"));
        assert_eq!(sent("é", Some("é"), CONTROL), None);
        assert_eq!(sent("shift", None, SHIFT), None);
    }

    #[test]
    fn pasted_text_can_not_end_itself() {
        assert_eq!(paste("a\r\nb\nc", TermMode::default()), "a\rb\rc");
        assert_eq!(paste("a\x1b[201~\nrm", TermMode::BRACKETED_PASTE), "\x1b[200~a[201~\nrm\x1b[201~");
    }

    #[test]
    fn programs_only_hear_of_the_pointer_if_they_ask() {
        let press = Pointer::Press(Button::Left);
        assert_eq!(pointer(press, (0, 0), NONE, TermMode::default()), None);
        let clicks = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(pointer(press, (0, 1), NONE, clicks).as_deref(), Some("\x1b[M !\""));
        assert_eq!(pointer(Pointer::Move(Some(Button::Left)), (0, 1), NONE, clicks), None);
        assert_eq!(pointer(press, (300, 1), NONE, clicks), None, "too far for this code");
        let all = TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        assert_eq!(pointer(press, (300, 1), CONTROL, all).as_deref(), Some("\x1b[<16;301;2M"));
        assert_eq!(pointer(Pointer::Release(Button::Right), (4, 1), NONE, all).as_deref(), Some("\x1b[<2;5;2m"));
        assert_eq!(pointer(Pointer::Move(None), (4, 1), NONE, all).as_deref(), Some("\x1b[<35;5;2M"));
        assert_eq!(pointer(Pointer::Press(Button::WheelDown), (4, 1), NONE, all).as_deref(), Some("\x1b[<65;5;2M"));
    }

    #[test]
    fn the_wheel_becomes_arrows() {
        assert_eq!(scroll(-2, TermMode::default()), "\x1b[A\x1b[A");
        assert_eq!(scroll(1, TermMode::APP_CURSOR), "\x1bOB");
    }
}
