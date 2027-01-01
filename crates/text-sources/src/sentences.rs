use std::fs;
use std::path::{Path, PathBuf};

use shared_errors::Error;

use crate::pattern::{Part, parse, refused};

const EXTENSION: &str = "ftl";
const ENGLISH: &str = "en";
const OUTPUT_VARIABLE: &str = "OUT_DIR";
const SENTENCES_FILE: &str = "english.rs";

pub fn build_sentences(locales: &Path) -> Result<(), Error> {
    println!("cargo:rerun-if-changed={}", locales.display());
    let output = folder(OUTPUT_VARIABLE)?.join(SENTENCES_FILE);
    let mut code = String::new();
    for (key, text) in literals(&read(&locales.join(ENGLISH))?)? {
        let name = key.replace('-', "_").to_ascii_uppercase();
        code.push_str(&format!("pub const {name}: &str = {text:?};\n"));
    }
    fs::write(&output, code).map_err(|error| file(&output, &error))
}

pub(crate) fn literals(source: &str) -> Result<Vec<(String, String)>, Error> {
    let mut found = Vec::new();
    for (key, message) in parse(source)? {
        let mut text = String::new();
        for part in &message {
            let Part::Literal(literal) = part else {
                return Err(refused(format!("{key}: a note takes no argument")));
            };
            text.push_str(literal);
        }
        found.push((key, text));
    }
    Ok(found)
}

pub(crate) fn file(path: &Path, error: &std::io::Error) -> Error {
    refused(format!("{}: {error}", path.display()))
}

pub(crate) fn read(folder: &Path) -> Result<String, Error> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(folder).map_err(|error| file(folder, &error))? {
        let path = entry.map_err(|error| file(folder, &error))?.path();
        if path.extension().is_some_and(|extension| extension == EXTENSION) {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err(refused(format!("{}: no language files", folder.display())));
    }
    paths.sort();
    let mut source = String::new();
    for path in paths {
        source.push_str(&fs::read_to_string(&path).map_err(|error| file(&path, &error))?);
        source.push('\n');
    }
    Ok(source)
}

fn folder(variable: &str) -> Result<PathBuf, Error> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| refused(format!("{variable} is not set")))
}
