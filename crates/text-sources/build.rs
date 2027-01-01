use std::path::Path;

use shared_errors::Error;

#[path = "src/pattern.rs"]
mod pattern;
#[path = "src/sentences.rs"]
mod sentences;

const SENTENCES_FOLDER: &str = "../texts/locales/core";

fn main() -> Result<(), Error> {
    println!("cargo:rerun-if-changed=build.rs");
    sentences::build_sentences(Path::new(SENTENCES_FOLDER))
}
