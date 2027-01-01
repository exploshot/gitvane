use std::path::PathBuf;

use text_sources::{Error, build, build_german, build_notes, build_table};

const MANIFEST_VARIABLE: &str = "CARGO_MANIFEST_DIR";
const OUTPUT_VARIABLE: &str = "OUT_DIR";
const LOCALES_FOLDER: &str = "locales";
const TEXTS_FILE: &str = "texts.rs";
const NOTES_SOURCE: &str = "errors/de.ftl";
const NOTES_FILE: &str = "errors.rs";
const CORE_FOLDER: &str = "core";
const TABLES: [(&str, &str); 2] =
    [("words/en.ftl", "english_words.rs"), ("words/de.ftl", "german_words.rs")];
const SENTENCES_SOURCE: &str = "sentences/de.ftl";
const SENTENCES_FILE: &str = "sentences.rs";

fn main() -> Result<(), Error> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={LOCALES_FOLDER}");
    let locales = folder(MANIFEST_VARIABLE)?.join(LOCALES_FOLDER);
    let output = folder(OUTPUT_VARIABLE)?;
    build_notes(&locales.join(NOTES_SOURCE), &locales.join(CORE_FOLDER), &output.join(NOTES_FILE))?;
    for (source, table) in TABLES {
        build_table(&locales.join(source), &output.join(table))?;
    }
    build_german(&locales.join(SENTENCES_SOURCE), &output.join(SENTENCES_FILE))?;
    build(&locales, &output.join(TEXTS_FILE))
}

fn folder(variable: &str) -> Result<PathBuf, Error> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| Error::Validation { reason: format!("{variable} is not set") })
}
