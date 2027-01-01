extern crate self as texts;

pub mod age;
pub mod ai_help;
pub mod consequence;
pub mod errors;
mod generate;
mod language;
pub mod outcomes;
mod pattern;
pub mod preview;
pub mod sentences;
mod words;

pub mod copy {
    include!(concat!(env!("OUT_DIR"), "/texts.rs"));
}

pub use generate::{build, build_german, build_table, generate};
pub use language::{
    Caption, Entry, Label, Language, Number, Sentence, Text, language, set_language,
};
pub use pattern::{ATTRIBUTES, Message, Part, parse};
pub use words::words;
