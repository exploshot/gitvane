pub fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

pub fn is_invisible_format(character: char) -> bool {
    is_bidi_control(character)
        || matches!(
            character,
            '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
        )
}

pub fn bounded_line(text: &str, limit: usize) -> String {
    text.trim()
        .chars()
        .filter(|character| !character.is_control() && !is_invisible_format(*character))
        .take(limit)
        .collect()
}
