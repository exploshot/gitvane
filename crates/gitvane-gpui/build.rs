use std::path::PathBuf;

use shared_errors::Error;

const FEATURE_VARIABLE: &str = "CARGO_FEATURE_QA_BRIDGE";
const PROFILE_VARIABLE: &str = "PROFILE";
const RELEASE_PROFILE: &str = "release";
const EXIT_REFUSED: i32 = 1;
const MANIFEST_VARIABLE: &str = "CARGO_MANIFEST_DIR";
const OUTPUT_VARIABLE: &str = "OUT_DIR";
const LOCALES_FOLDER: &str = "locales";
const TEXTS_FILE: &str = "texts.rs";

fn main() -> Result<(), Error> {
    texts::build_sentences(&folder(MANIFEST_VARIABLE)?.join("locales/sentences"))?;
    let bridge = std::env::var_os(FEATURE_VARIABLE).is_some();
    let release = std::env::var(PROFILE_VARIABLE).is_ok_and(|profile| profile == RELEASE_PROFILE);
    if bridge && release {
        eprintln!("the qa-bridge feature is development-only and refuses the release profile");
        std::process::exit(EXIT_REFUSED);
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={LOCALES_FOLDER}");
    let locales = folder(MANIFEST_VARIABLE)?.join(LOCALES_FOLDER);
    texts::build(&locales, &folder(OUTPUT_VARIABLE)?.join(TEXTS_FILE))
}

fn folder(variable: &str) -> Result<PathBuf, Error> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| Error::Validation { reason: format!("{variable} is not set") })
}
