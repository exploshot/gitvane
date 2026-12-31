extern crate self as texts;

pub mod errors;
mod generate;
mod language;
mod pattern;

pub use generate::{build, generate};
pub use language::{Caption, Entry, Label, Language, Number, Text, language, set_language};
pub use pattern::{ATTRIBUTES, Message, Part, parse};
