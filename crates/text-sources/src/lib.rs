mod generate;
mod pattern;
mod sentences;

pub mod copy {
    include!(concat!(env!("OUT_DIR"), "/english.rs"));
}

pub use generate::{build, build_german, build_notes, build_table, generate, slug};
pub use pattern::{ATTRIBUTES, Message, Part, parse};
pub use sentences::build_sentences;
pub use shared_errors::Error;
