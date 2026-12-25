const BRACKETED_START: &[u8] = b"\x1b[200~";
const BRACKETED_END: &[u8] = b"\x1b[201~";

fn is_direction_or_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

pub(crate) fn normalize_line_endings(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push('\r');
            }
            '\n' => normalized.push('\r'),
            other => normalized.push(other),
        }
    }
    normalized
}

pub(crate) fn strip_unsafe_control_characters(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control() || matches!(*character, '\t' | '\r'))
        .collect()
}

pub(crate) fn sanitize_paste(text: &str) -> String {
    strip_unsafe_control_characters(&normalize_line_endings(text))
}

pub(crate) fn encode_paste(sanitized: &str, bracketed_paste_mode: bool) -> Vec<u8> {
    if !bracketed_paste_mode {
        return sanitized.as_bytes().to_vec();
    }
    let mut payload =
        Vec::with_capacity(sanitized.len() + BRACKETED_START.len() + BRACKETED_END.len());
    payload.extend_from_slice(BRACKETED_START);
    payload.extend_from_slice(sanitized.as_bytes());
    payload.extend_from_slice(BRACKETED_END);
    payload
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastePreviewLine {
    pub text: String,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastePreview {
    pub line_count: usize,
    pub invisible_char_count: usize,
    pub lines: Vec<PastePreviewLine>,
}

fn render_preview_line(line: &str) -> PastePreviewLine {
    let mut text = String::new();
    let mut shown = 0_usize;
    let mut cut = false;
    for character in line.chars() {
        if shown >= crate::limits::MAX_PASTE_LINE_DISPLAY_CHARS {
            cut = true;
            break;
        }
        if is_direction_or_invisible(character) {
            text.push_str(&format!("U+{:04X}", character as u32));
        } else {
            text.push(character);
        }
        shown += 1;
    }
    PastePreviewLine { text, cut }
}

pub(crate) fn needs_confirmation(sanitized: &str) -> Option<PastePreview> {
    let has_line_break = sanitized.contains('\r');
    let invisible_char_count =
        sanitized.chars().filter(|character| is_direction_or_invisible(*character)).count();
    if !has_line_break && invisible_char_count == 0 {
        return None;
    }
    let line_count = sanitized.matches('\r').count() + usize::from(!sanitized.is_empty());
    let lines = sanitized.split('\r').map(render_preview_line).collect();
    Some(PastePreview { line_count, invisible_char_count, lines })
}
