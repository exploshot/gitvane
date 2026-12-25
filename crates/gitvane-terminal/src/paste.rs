const BRACKETED_START: &[u8] = b"\x1b[200~";
const BRACKETED_END: &[u8] = b"\x1b[201~";

fn is_direction_or_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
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
pub struct PastePreview {
    pub line_count: usize,
    pub suspicious_code_points: Vec<u32>,
}

pub(crate) fn needs_confirmation(sanitized: &str) -> Option<PastePreview> {
    let line_count = sanitized.matches('\r').count() + usize::from(!sanitized.is_empty());
    let suspicious_code_points: Vec<u32> = sanitized
        .chars()
        .filter(|character| is_direction_or_invisible(*character))
        .map(|character| character as u32)
        .collect();
    let has_line_break = sanitized.contains('\r');
    if has_line_break || !suspicious_code_points.is_empty() {
        Some(PastePreview { line_count, suspicious_code_points })
    } else {
        None
    }
}
