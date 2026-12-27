pub fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

pub fn needs_escape(character: char) -> bool {
    character.is_control() || is_invisible_format(character)
}

pub fn escape_control(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if needs_escape(character) {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

const EMOJI_PRESENTATION: char = '\u{fe0f}';

pub fn is_invisible_format(character: char) -> bool {
    is_bidi_control(character)
        || matches!(
            character,
            '\u{00ad}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

pub fn hides_in_confirmed_text(character: char) -> bool {
    character != EMOJI_PRESENTATION
        && (is_invisible_format(character) || is_default_ignorable(character))
}

fn is_default_ignorable(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{034f}'
            | '\u{061c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn is_emoji_base(character: char) -> bool {
    matches!(
        character,
        '\u{00a9}'
            | '\u{00ae}'
            | '\u{203c}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2194}'..='\u{21aa}'
            | '\u{2300}'..='\u{23ff}'
            | '\u{24c2}'
            | '\u{25aa}'..='\u{27bf}'
            | '\u{2934}'..='\u{2935}'
            | '\u{2b05}'..='\u{2b55}'
            | '\u{3030}'
            | '\u{303d}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{1f000}'..='\u{1faff}'
    )
}

fn joins_emoji(
    previous: Option<char>,
    follows_emoji: bool,
    character: char,
    next: Option<char>,
) -> bool {
    match character {
        '\u{fe0e}' | '\u{fe0f}' => previous.is_some_and(|previous| {
            is_emoji_base(previous)
                || (matches!(previous, '0'..='9' | '#' | '*') && next == Some('\u{20e3}'))
        }),
        '\u{200d}' => follows_emoji && next.is_some_and(is_emoji_base),
        _ => false,
    }
}

pub fn bounded_line(text: &str, limit: usize) -> String {
    bounded(text.trim(), limit, |_| false)
}

pub fn bounded_passage(text: &str, limit: usize) -> String {
    bounded(text.trim(), limit, |character| matches!(character, '\n' | '\t'))
}

pub fn bounded_indented_line(text: &str, limit: usize) -> String {
    bounded(text, limit, |character| character == '\t')
}

fn bounded(text: &str, limit: usize, kept: impl Fn(char) -> bool) -> String {
    text.chars()
        .filter(|character| {
            kept(*character) || !(character.is_control() || is_invisible_format(*character))
        })
        .take(limit)
        .collect()
}

pub fn revealed(text: &str, limit: usize, kept: impl Fn(char) -> bool) -> (String, bool) {
    let mut shown = String::new();
    let mut length = 0;
    let mut previous = None;
    let mut follows_emoji = false;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let joins = joins_emoji(previous, follows_emoji, character, characters.peek().copied());
        let concealed = character.is_control()
            || is_invisible_format(character)
            || is_default_ignorable(character);
        let hidden = concealed && !joins && !kept(character);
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
        follows_emoji = is_emoji_base(character) || joins;
        previous = Some(character);
    }
    (shown, false)
}

pub fn sanitize_lines(value: &str) -> String {
    value
        .trim_end()
        .split('\n')
        .map(|line| sanitize(line.trim_end_matches('\r')))
        .collect::<Vec<_>>()
        .join("\n")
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
