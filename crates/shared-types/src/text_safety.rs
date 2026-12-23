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
    bounded(text, limit, |_| false)
}

pub fn bounded_passage(text: &str, limit: usize) -> String {
    bounded(text, limit, |character| matches!(character, '\n' | '\t'))
}

fn bounded(text: &str, limit: usize, kept: impl Fn(char) -> bool) -> String {
    text.trim()
        .chars()
        .filter(|character| {
            kept(*character) || !(character.is_control() || is_invisible_format(*character))
        })
        .take(limit)
        .collect()
}

pub fn revealed(text: &str, limit: usize, kept: impl Fn(char) -> bool) -> (String, bool) {
    let mut shown = String::new();
    let mut length = 0;
    for character in text.chars() {
        let hidden = !kept(character) && (character.is_control() || is_invisible_format(character));
        let piece = if hidden { character.escape_unicode().count() } else { 1 };
        if length + piece > limit {
            return (shown, true);
        }
        length += piece;
        if hidden {
            shown.extend(character.escape_unicode());
        } else {
            shown.push(character);
        }
    }
    (shown, false)
}

pub fn sanitize(value: &str) -> String {
    let mut safe = String::new();
    for character in value.chars() {
        match character {
            '\n' => safe.push_str("\\n"),
            '\r' => safe.push_str("\\r"),
            '\t' => safe.push_str("\\t"),
            value if value.is_control() || is_bidi_control(value) => {
                safe.extend(value.escape_unicode());
            }
            value => safe.push(value),
        }
    }
    safe
}
