extern crate self as texts;

pub mod age;
pub mod ai_help;
pub mod consequence;
pub mod errors;
mod language;
pub mod outcomes;
pub mod preview;
pub mod sentences;
mod words;

pub mod copy {
    include!(concat!(env!("OUT_DIR"), "/texts.rs"));
    pub use text_sources::copy::*;
}

pub use language::{
    Caption, Entry, Label, Language, Number, Sentence, Text, language, set_language,
};
pub use text_sources::{
    ATTRIBUTES, Message, Part, build, build_german, build_sentences, build_table, generate, parse,
};
pub use words::words;
