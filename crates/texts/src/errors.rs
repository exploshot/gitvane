use shared_errors::ErrorClass;
pub use text_sources::slug;

use crate::{Language, Text, copy, language};

include!(concat!(env!("OUT_DIR"), "/errors.rs"));

pub fn error_note(code: &str, class: ErrorClass, message: &str) -> &'static str {
    match german_note(message).or_else(|| german_note(code)) {
        Some(note) => note,
        None => class_note(class).as_str(),
    }
}

pub fn shown(sentence: &str) -> &str {
    match (language(), german_note(sentence)) {
        (Language::German, Some(note)) => note,
        _ => sentence,
    }
}

pub fn shown_reason(reason: impl ToString) -> String {
    shown(&reason.to_string()).to_owned()
}

pub(crate) fn german_note(sentence: &str) -> Option<&'static str> {
    let slug = slug(sentence);
    let found = NOTES.binary_search_by_key(&slug.as_str(), |(key, _)| *key).ok()?;
    Some(NOTES[found].1)
}

fn class_note(class: ErrorClass) -> Text {
    match class {
        ErrorClass::InvalidInput => copy::ERROR_CLASS_INVALID_INPUT,
        ErrorClass::NotFound => copy::ERROR_CLASS_NOT_FOUND,
        ErrorClass::Refused => copy::ERROR_CLASS_REFUSED,
        ErrorClass::Conflict => copy::ERROR_CLASS_CONFLICT,
        ErrorClass::Busy => copy::ERROR_CLASS_BUSY,
        ErrorClass::Credential => copy::ERROR_CLASS_CREDENTIAL,
        ErrorClass::Transport => copy::ERROR_CLASS_TRANSPORT,
        ErrorClass::Unavailable => copy::ERROR_CLASS_UNAVAILABLE,
        ErrorClass::Internal => copy::ERROR_CLASS_INTERNAL,
    }
}
