use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use shared_types::child_environment::{
    DRAWING_VARIABLES, OWN_VARIABLES_MARKER, USER_VALUE_PREFIX, cleaned,
};

const DIRECT_START: &str = "Command::new(";
const FOREIGN_BUILDER: &str = "clap::Command::new(";
const BUILDER_START: &str = "child_environment::command(";
const BUILDER_FILE: &str = "shared-types/src/child_environment.rs";
const OPEN_FILES: [&str; 2] = ["engine/lore-wire/src/client.rs", "webview-wpe/src/isolation.rs"];
const START_SITE_FLOOR: usize = 25;
const SOURCE_DIRECTORY: &str = "src";
const TEST_ONLY_CRATE: &str = "test-support/";

fn rust_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

fn crate_sources(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        if path.join(SOURCE_DIRECTORY).is_dir() {
            rust_files(&path.join(SOURCE_DIRECTORY), files);
        }
        crate_sources(&path, files);
    }
}

#[test]
fn every_program_is_started_through_the_child_environment_builder() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    crate_sources(crates, &mut files);
    files.sort();
    files.dedup();
    let mut built = 0;
    let mut direct = Vec::new();
    for file in files {
        let name = file.strip_prefix(crates).unwrap().to_str().unwrap().to_owned();
        if name.starts_with(TEST_ONLY_CRATE) {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap();
        built += source.matches(BUILDER_START).count();
        let starts = source.matches(DIRECT_START).count() - source.matches(FOREIGN_BUILDER).count();
        if starts > 0 && name != BUILDER_FILE && !OPEN_FILES.contains(&name.as_str()) {
            direct.push(name);
        }
    }
    assert!(built >= START_SITE_FLOOR, "start sites found: {built}");
    assert!(direct.is_empty(), "programs started past the builder: {direct:?}");
}

fn variables(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs.iter().map(|(name, value)| (name.into(), value.into())).collect()
}

fn sorted(variables: Vec<(OsString, OsString)>) -> Vec<(OsString, OsString)> {
    variables.into_iter().collect::<BTreeMap<_, _>>().into_iter().collect()
}

#[test]
fn own_drawing_variables_are_removed_and_the_value_of_the_user_returns() {
    let [vulkan, egl, gl, _] = DRAWING_VARIABLES;
    let marked = format!(" {vulkan} {egl}");
    let saved = format!("{USER_VALUE_PREFIX}{egl}");
    let cleaned = cleaned(variables(&[
        (OWN_VARIABLES_MARKER, &marked),
        (vulkan, "ours"),
        (egl, "ours"),
        (&saved, ""),
        (gl, "theirs"),
        ("HOME", "home"),
    ]));
    assert_eq!(cleaned, sorted(variables(&[("HOME", "home"), (gl, "theirs"), (egl, "")])));
}

#[test]
fn an_environment_without_the_marker_is_unchanged() {
    let [vulkan, ..] = DRAWING_VARIABLES;
    let given = variables(&[("HOME", "home"), (vulkan, "theirs")]);
    assert_eq!(cleaned(given.clone()), sorted(given));
}
