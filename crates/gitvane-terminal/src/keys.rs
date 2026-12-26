use alacritty_terminal::term::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub command: bool,
}

impl KeyModifiers {
    fn is_empty(self) -> bool {
        self == KeyModifiers::default()
    }

    fn modifier_parameter(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.control)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeypadKey {
    Digit(u8),
    Enter,
    Add,
    Subtract,
    Multiply,
    Divide,
    Decimal,
    Separator,
    Equal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Function(u8),
    Keypad(KeypadKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPress {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    Written,
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    Down,
    Up,
    Drag,
    Move,
    ScrollUp,
    ScrollDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseReport {
    pub kind: MouseEventKind,
    pub button: MouseButton,
    pub column: u16,
    pub row: u16,
    pub modifiers: KeyModifiers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollBy {
    Lines(i32),
    PageUp,
    PageDown,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Simple,
    Word,
    Line,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionChange {
    Start { kind: SelectionKind, column: u16, row: i32 },
    Extend { column: u16, row: i32 },
    Clear,
}

fn control_byte(character: char) -> Option<u8> {
    let upper = character.to_ascii_uppercase();
    match upper {
        'A'..='Z' => Some(upper as u8 - b'A' + 1),
        '@' | ' ' | '2' => Some(0x00),
        '[' | '3' => Some(0x1B),
        '\\' | '4' => Some(0x1C),
        ']' | '5' => Some(0x1D),
        '^' | '6' => Some(0x1E),
        '_' | '/' | '7' => Some(0x1F),
        '?' | '8' => Some(0x7F),
        _ => None,
    }
}

fn cursor_letter(code: KeyCode) -> Option<u8> {
    match code {
        KeyCode::Up => Some(b'A'),
        KeyCode::Down => Some(b'B'),
        KeyCode::Right => Some(b'C'),
        KeyCode::Left => Some(b'D'),
        KeyCode::Home => Some(b'H'),
        KeyCode::End => Some(b'F'),
        _ => None,
    }
}

fn tilde_code(code: KeyCode) -> Option<u8> {
    match code {
        KeyCode::Insert => Some(2),
        KeyCode::Delete => Some(3),
        KeyCode::PageUp => Some(5),
        KeyCode::PageDown => Some(6),
        KeyCode::Function(number) => match number {
            5 => Some(15),
            6 => Some(17),
            7 => Some(18),
            8 => Some(19),
            9 => Some(20),
            10 => Some(21),
            11 => Some(23),
            12 => Some(24),
            _ => None,
        },
        _ => None,
    }
}

fn function_ss3_letter(number: u8) -> Option<u8> {
    match number {
        1 => Some(b'P'),
        2 => Some(b'Q'),
        3 => Some(b'R'),
        4 => Some(b'S'),
        _ => None,
    }
}

fn encode_cursor_sequence(letter: u8, modifiers: KeyModifiers, application: bool) -> Vec<u8> {
    if modifiers.is_empty() {
        if application { vec![0x1B, b'O', letter] } else { vec![0x1B, b'[', letter] }
    } else {
        format!("\x1b[1;{}{}", modifiers.modifier_parameter(), letter as char).into_bytes()
    }
}

fn encode_tilde_sequence(code: u8, modifiers: KeyModifiers) -> Vec<u8> {
    if modifiers.is_empty() {
        format!("\x1b[{code}~").into_bytes()
    } else {
        format!("\x1b[{code};{}~", modifiers.modifier_parameter()).into_bytes()
    }
}

fn encode_keypad(key: KeypadKey, modifiers: KeyModifiers, application: bool) -> Option<Vec<u8>> {
    let (normal, letter) = match key {
        KeypadKey::Digit(digit @ 0..=9) => (b'0' + digit, b'p' + digit),
        KeypadKey::Digit(_) => return None,
        KeypadKey::Enter => (b'\r', b'M'),
        KeypadKey::Add => (b'+', b'k'),
        KeypadKey::Subtract => (b'-', b'm'),
        KeypadKey::Multiply => (b'*', b'j'),
        KeypadKey::Divide => (b'/', b'o'),
        KeypadKey::Decimal => (b'.', b'n'),
        KeypadKey::Separator => (b',', b'l'),
        KeypadKey::Equal => (b'=', b'X'),
    };
    if application {
        if modifiers.is_empty() {
            Some(vec![0x1b, b'O', letter])
        } else {
            Some(format!("\x1bO{}{}", modifiers.modifier_parameter(), letter as char).into_bytes())
        }
    } else {
        let mut bytes = vec![normal];
        if modifiers.alt {
            bytes.insert(0, 0x1b);
        }
        Some(bytes)
    }
}

fn base_encoding(key: &KeyPress, mode: &TermMode) -> Option<Vec<u8>> {
    match key.code {
        KeyCode::Keypad(keypad) => {
            encode_keypad(keypad, key.modifiers, mode.contains(TermMode::APP_KEYPAD))
        }
        KeyCode::Char(character) if key.modifiers.control => {
            control_byte(character).map(|byte| vec![byte])
        }
        KeyCode::Char(character) => Some(character.to_string().into_bytes()),
        KeyCode::Enter if mode.contains(TermMode::LINE_FEED_NEW_LINE) => Some(b"\r\n".to_vec()),
        KeyCode::Enter => Some(vec![b'\r']),
        KeyCode::Tab if key.modifiers.shift => Some(b"\x1b[Z".to_vec()),
        KeyCode::Tab => Some(vec![b'\t']),
        KeyCode::Backspace if key.modifiers.control => Some(vec![0x08]),
        KeyCode::Backspace => Some(vec![0x7F]),
        KeyCode::Escape => Some(vec![0x1B]),
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Home
        | KeyCode::End => {
            let letter = cursor_letter(key.code)?;
            Some(encode_cursor_sequence(letter, key.modifiers, mode.contains(TermMode::APP_CURSOR)))
        }
        KeyCode::PageUp | KeyCode::PageDown | KeyCode::Insert | KeyCode::Delete => {
            let code = tilde_code(key.code)?;
            Some(encode_tilde_sequence(code, key.modifiers))
        }
        KeyCode::Function(number @ 1..=4) => {
            let letter = function_ss3_letter(number)?;
            Some(encode_cursor_sequence(letter, key.modifiers, true))
        }
        KeyCode::Function(_) => {
            let code = tilde_code(key.code)?;
            Some(encode_tilde_sequence(code, key.modifiers))
        }
    }
}

fn encode_command_line_edit(key: &KeyPress) -> Option<Vec<u8>> {
    if key.modifiers != (KeyModifiers { command: true, ..KeyModifiers::default() }) {
        return None;
    }
    let letter = match key.code {
        KeyCode::Left => 'a',
        KeyCode::Right => 'e',
        KeyCode::Backspace => 'u',
        _ => return None,
    };
    control_byte(letter).map(|byte| vec![byte])
}

pub(crate) fn encode_key(key: &KeyPress, mode: &TermMode) -> Option<Vec<u8>> {
    if key.modifiers.command {
        return encode_command_line_edit(key);
    }
    let mut key = *key;
    if let KeyCode::Function(number @ 13..=63) = key.code {
        let group = (number - 1) / 12;
        key.modifiers.shift |= matches!(group, 1 | 3 | 5);
        key.modifiers.control |= matches!(group, 2 | 3);
        key.modifiers.alt |= matches!(group, 4 | 5);
        key.code = KeyCode::Function((number - 1) % 12 + 1);
    }
    let mut bytes = base_encoding(&key, mode)?;
    if key.modifiers.alt
        && matches!(
            key.code,
            KeyCode::Char(_) | KeyCode::Enter | KeyCode::Tab | KeyCode::Backspace | KeyCode::Escape
        )
    {
        bytes.insert(0, 0x1B);
    }
    Some(bytes)
}

fn mouse_button_code(button: MouseButton, kind: MouseEventKind) -> u8 {
    match kind {
        MouseEventKind::ScrollUp => 64,
        MouseEventKind::ScrollDown => 65,
        _ => match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::None => 3,
        },
    }
}

fn mouse_modifier_bits(modifiers: KeyModifiers) -> u8 {
    u8::from(modifiers.shift) * 4 + u8::from(modifiers.alt) * 8 + u8::from(modifiers.control) * 16
}

fn reporting_mode_active(mode: &TermMode, kind: MouseEventKind) -> bool {
    match kind {
        MouseEventKind::Move => mode.contains(TermMode::MOUSE_MOTION),
        MouseEventKind::Drag => {
            mode.contains(TermMode::MOUSE_DRAG) || mode.contains(TermMode::MOUSE_MOTION)
        }
        _ => {
            mode.contains(TermMode::MOUSE_REPORT_CLICK)
                || mode.contains(TermMode::MOUSE_DRAG)
                || mode.contains(TermMode::MOUSE_MOTION)
        }
    }
}

pub(crate) fn encode_mouse(report: MouseReport, mode: &TermMode) -> Option<Vec<u8>> {
    if report.modifiers.shift
        || report.modifiers.command
        || !reporting_mode_active(mode, report.kind)
    {
        return None;
    }
    let mut code =
        mouse_button_code(report.button, report.kind) + mouse_modifier_bits(report.modifiers);
    if matches!(report.kind, MouseEventKind::Drag | MouseEventKind::Move) {
        code += 32;
    }
    let column = report.column.saturating_add(1);
    let row = report.row.saturating_add(1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let final_byte = if matches!(report.kind, MouseEventKind::Up) { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{column};{row}{final_byte}").into_bytes());
    }
    if matches!(report.kind, MouseEventKind::Up) {
        code = 3 + mouse_modifier_bits(report.modifiers);
    }
    if mode.contains(TermMode::UTF8_MOUSE) {
        if column > 2015 || row > 2015 {
            return None;
        }
        let mut bytes = vec![0x1b, b'[', b'M', code + 32];
        for value in [column, row] {
            let character = char::from_u32(u32::from(value) + 32)?;
            let mut buffer = [0; 4];
            bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
        }
        return Some(bytes);
    }
    if column > 223 || row > 223 {
        return None;
    }
    Some(vec![0x1B, b'[', b'M', code + 32, (column + 32) as u8, (row + 32) as u8])
}
