use std::fs;
use std::path::{Path, PathBuf};

use shared_errors::Error;

const MANIFEST_VARIABLE: &str = "CARGO_MANIFEST_DIR";
const OUTPUT_VARIABLE: &str = "OUT_DIR";
const LOCALES_FOLDER: &str = "locales";
const TEXTS_FILE: &str = "texts.rs";
const HELP_FOLDER: &str = "help";
const HELP_PREFIX: &str = "de";
const HELP_EXTENSION: &str = "ftl";
const HELP_FILE: &str = "help_de.ftl";

fn main() -> Result<(), Error> {
    texts::build_sentences(&folder(MANIFEST_VARIABLE)?.join("locales/sentences"))?;
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={LOCALES_FOLDER}");
    let locales = folder(MANIFEST_VARIABLE)?.join(LOCALES_FOLDER);
    let output = folder(OUTPUT_VARIABLE)?;
    join_help(&locales.join(HELP_FOLDER), &output.join(HELP_FILE))?;
    texts::build(&locales, &output.join(TEXTS_FILE))
}

fn join_help(help: &Path, output: &Path) -> Result<(), Error> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(help).map_err(|error| unusable(help, &error))? {
        let path = entry.map_err(|error| unusable(help, &error))?.path();
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(HELP_PREFIX));
        if named && path.extension().is_some_and(|extension| extension == HELP_EXTENSION) {
            paths.push(path);
        }
    }
    paths.sort();
    let mut source = String::new();
    for path in paths {
        source.push_str(&fs::read_to_string(&path).map_err(|error| unusable(&path, &error))?);
        source.push('\n');
    }
    texts::parse(&source)?;
    fs::write(output, source).map_err(|error| unusable(output, &error))
}

fn unusable(path: &Path, error: &std::io::Error) -> Error {
    Error::Validation { reason: format!("{}: {error}", path.display()) }
}

fn folder(variable: &str) -> Result<PathBuf, Error> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| Error::Validation { reason: format!("{variable} is not set") })
}
