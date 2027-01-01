use std::fmt::Debug;

use crate::{Language, language};

mod english {
    include!(concat!(env!("OUT_DIR"), "/english_words.rs"));
}

mod german {
    include!(concat!(env!("OUT_DIR"), "/german_words.rs"));
}

const PRESENT: &str = "Some";

pub fn words(value: &(impl Debug + ?Sized)) -> String {
    let source = format!("{value:?}");
    let mut shown = String::new();
    let mut brackets = Vec::new();
    let mut rest = source.as_str();
    while let Some(first) = rest.chars().next() {
        let (token, after) = rest.split_at(token_length(rest, first));
        rest = after;
        match first {
            '"' => shown.push_str(token),
            ' ' if rest.starts_with('}') => {}
            '(' | '{' => {
                let kept = !shown.ends_with(PRESENT);
                if kept {
                    shown.push_str(if shown.ends_with(char::is_alphanumeric) { " (" } else { "(" });
                } else {
                    shown.truncate(shown.len() - PRESENT.len());
                }
                brackets.push(kept);
                rest = rest.trim_start();
            }
            ')' | '}' => {
                if brackets.pop() == Some(true) {
                    shown.push(')');
                }
            }
            _ if token == PRESENT => shown.push_str(token),
            _ if first.is_ascii_alphabetic() => shown.push_str(&word(token)),
            _ => shown.push_str(token),
        }
    }
    shown
}

fn token_length(rest: &str, first: char) -> usize {
    let mut escaped = false;
    let end = if first == '"' {
        rest[1..].find(|character: char| {
            let closes = character == '"' && !escaped;
            escaped = character == '\\' && !escaped;
            closes
        })
    } else if first.is_ascii_alphabetic() {
        rest.find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
    } else {
        return first.len_utf8();
    };
    match end {
        Some(end) if first == '"' => end + 2,
        Some(end) => end,
        None => rest.len(),
    }
}

fn word(name: &str) -> String {
    let mut slug = String::new();
    for character in name.chars() {
        if (character.is_ascii_uppercase() || character == '_') && !slug.is_empty() {
            slug.push('-');
        }
        if character != '_' {
            slug.push(character.to_ascii_lowercase());
        }
    }
    let table = match language() {
        Language::English => english::NOTES,
        Language::German => german::NOTES,
    };
    match table.iter().find(|(key, _)| *key == slug) {
        Some((_, text)) => (*text).to_owned(),
        None => slug.replace('-', " "),
    }
}
