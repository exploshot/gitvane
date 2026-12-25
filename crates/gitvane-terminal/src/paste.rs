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
    pub preview_text: String,
    pub truncated_lines: usize,
    pub suspicious_code_points: Vec<u32>,
}

fn render_preview_line(line: &str) -> String {
    line.chars()
        .map(|character| {
            if is_direction_or_invisible(character) {
                format!("U+{:04X}", character as u32)
            } else {
                character.to_string()
            }
        })
        .collect()
}

pub(crate) fn needs_confirmation(sanitized: &str) -> Option<PastePreview> {
    let has_line_break = sanitized.contains('\r');
    let mut suspicious_code_points: Vec<u32> = Vec::new();
    let mut has_suspicious = false;
    for character in sanitized.chars() {
        if is_direction_or_invisible(character) {
            has_suspicious = true;
            let code = character as u32;
            if suspicious_code_points.len() < crate::limits::MAX_PASTE_SUSPICIOUS_CODE_POINTS
                && !suspicious_code_points.contains(&code)
            {
                suspicious_code_points.push(code);
            }
        }
    }
    if !has_line_break && !has_suspicious {
        return None;
    }
    let line_count = sanitized.matches('\r').count() + usize::from(!sanitized.is_empty());
    let shown_lines: Vec<String> = sanitized
        .split('\r')
        .take(crate::limits::MAX_PASTE_PREVIEW_LINES)
        .map(render_preview_line)
        .collect();
    let truncated_lines = line_count.saturating_sub(shown_lines.len());
    let preview_text = shown_lines.join("\n");
    Some(PastePreview { line_count, preview_text, truncated_lines, suspicious_code_points })
}
