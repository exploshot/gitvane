use std::path::PathBuf;

use shared_errors::Error;

#[path = "src/generate.rs"]
mod generate;
#[path = "src/pattern.rs"]
mod pattern;

const MANIFEST_VARIABLE: &str = "CARGO_MANIFEST_DIR";
const OUTPUT_VARIABLE: &str = "OUT_DIR";
const LOCALES_FOLDER: &str = "locales";
const TEXTS_FILE: &str = "texts.rs";
const TABLES: [(&str, &str); 3] = [
    ("errors/de.ftl", "errors.rs"),
    ("words/en.ftl", "english_words.rs"),
    ("words/de.ftl", "german_words.rs"),
];
const SENTENCES_SOURCE: &str = "sentences/de.ftl";
const SENTENCES_FILE: &str = "sentences.rs";

fn main() -> Result<(), Error> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={LOCALES_FOLDER}");
    let locales = folder(MANIFEST_VARIABLE)?.join(LOCALES_FOLDER);
    let output = folder(OUTPUT_VARIABLE)?;
    for (source, table) in TABLES {
        generate::build_table(&locales.join(source), &output.join(table))?;
    }
    generate::build_german(&locales.join(SENTENCES_SOURCE), &output.join(SENTENCES_FILE))?;
    generate::build(&locales, &output.join(TEXTS_FILE))
}

fn folder(variable: &str) -> Result<PathBuf, Error> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| Error::Validation { reason: format!("{variable} is not set") })
}
