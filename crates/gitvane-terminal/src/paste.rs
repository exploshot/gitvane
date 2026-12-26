const BRACKETED_START: &[u8] = b"\x1b[200~";
const BRACKETED_END: &[u8] = b"\x1b[201~";

fn is_direction_or_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{2800}'
            | '\u{FFF9}'..='\u{FFFB}'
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

fn is_emoji_joiner_or_variation_selector(character: char) -> bool {
    matches!(character, '\u{200D}' | '\u{FE0F}')
}

fn is_emoji_pictograph(character: char) -> bool {
    matches!(
        character,
        '\u{1F000}'..='\u{1FFFF}' | '\u{2600}'..='\u{27BF}' | '\u{2B00}'..='\u{2BFF}'
    )
}

fn hidden_chars_in_typed_text(sanitized: &str) -> usize {
    sanitized
        .chars()
        .filter(|character| {
            is_direction_or_invisible(*character)
                && !is_emoji_joiner_or_variation_selector(*character)
        })
        .count()
}

fn hidden_chars_in_paste(sanitized: &str) -> usize {
    let chars: Vec<char> = sanitized.chars().collect();
    let mut count = 0;
    for (index, &character) in chars.iter().enumerate() {
        if !is_direction_or_invisible(character) {
            continue;
        }
        if is_emoji_joiner_or_variation_selector(character) {
            let before = index.checked_sub(1).map(|previous| chars[previous]);
            let after = chars.get(index + 1).copied();
            if before.is_some_and(is_emoji_pictograph) || after.is_some_and(is_emoji_pictograph) {
                continue;
            }
        }
        count += 1;
    }
    count
}

pub(crate) fn typed_text_needs_confirmation(sanitized: &str, ask_multiline: bool) -> bool {
    (ask_multiline && sanitized.contains('\r')) || hidden_chars_in_typed_text(sanitized) > 0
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastePreview {
    pub line_count: usize,
    pub invisible_char_count: usize,
    pub lines: Vec<PastePreviewLine>,
}

fn is_run_whitespace(character: char) -> bool {
    matches!(
        character,
        ' ' | '\t' | '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

fn whitespace_run_label(run: &str) -> String {
    let mut characters = run.chars();
    let first = characters.next();
    if characters.any(|character| Some(character) != first) {
        return "blanks".to_owned();
    }
    match first {
        Some('\t') => "tabs".to_owned(),
        Some(other) if other != ' ' => format!("U+{:04X}", u32::from(other)),
        _ => "spaces".to_owned(),
    }
}

fn push_whitespace_run(text: &mut String, run: &mut String) {
    let count = run.chars().count();
    if count >= crate::limits::PASTE_PREVIEW_RUN_THRESHOLD {
        text.push_str(&format!("[{count} {}]", whitespace_run_label(run)));
    } else {
        text.push_str(run);
    }
    run.clear();
}

fn render_preview_line(line: &str) -> PastePreviewLine {
    let mut text = String::with_capacity(line.len());
    let mut run = String::new();
    for character in line.chars() {
        if is_run_whitespace(character) {
            run.push(character);
            continue;
        }
        push_whitespace_run(&mut text, &mut run);
        if is_direction_or_invisible(character) {
            text.push_str(&format!("U+{:04X}", u32::from(character)));
        } else {
            text.push(character);
        }
    }
    push_whitespace_run(&mut text, &mut run);
    PastePreviewLine { text }
}

pub(crate) fn exceeds_preview_limit(sanitized: &str) -> bool {
    sanitized.chars().count() > crate::limits::MAX_PASTE_PREVIEW_CHARS
}

pub(crate) fn needs_confirmation(sanitized: &str, ask_multiline: bool) -> Option<PastePreview> {
    let ask_for_lines = ask_multiline && sanitized.contains('\r');
    let invisible_char_count = hidden_chars_in_paste(sanitized);
    if !ask_for_lines && invisible_char_count == 0 {
        return None;
    }
    let line_count = sanitized.matches('\r').count() + usize::from(!sanitized.is_empty());
    let lines = sanitized.split('\r').map(render_preview_line).collect();
    Some(PastePreview { line_count, invisible_char_count, lines })
}
