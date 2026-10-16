#![cfg(unix)]

use crate::common::script_fixture;

use std::path::Path;

use script_fixture::{BODY_SHIM, body_path, write_executable};

#[test]
fn executable_uses_prebuilt_inode_while_body_is_open_for_writing() {
    let root = tempfile::tempdir().expect("temporary directory");
    let executable = root.path().join("program");
    write_executable(&executable, "printf 'ready\\n'");
    let writer = std::fs::OpenOptions::new()
        .write(true)
        .open(body_path(&executable))
        .expect("open body for writing");
    assert_eq!(std::fs::read_link(&executable).expect("read link"), Path::new(BODY_SHIM));
    let output = std::process::Command::new(&executable).output().expect("execute shim");
    assert!(output.status.success());
    assert_eq!(output.stdout, b"ready\n");
    drop(writer);
}

const SHELL_PREFIX: &[u8] = concat!("#!", "/bin/sh").as_bytes();
// see NGG-1926
// see NGG-1826
const EXPECTED_SHELL_FILE_COUNT: usize = 79;
const MIN_SHELL_FILE_POPULATION: usize = 30;
const IGNORED_SIDECAR_OUTPUT: &str = "src-tauri/binaries";

fn count_shell_files(directory: &Path, ignored: &Path) -> usize {
    std::fs::read_dir(directory)
        .expect("read source tree")
        .map(|entry| {
            let path = entry.expect("source entry").path();
            if path == ignored {
                0
            } else if path.is_dir() {
                count_shell_files(&path, ignored)
            } else {
                usize::from(
                    std::fs::read(path)
                        .expect("read source file")
                        .windows(SHELL_PREFIX.len())
                        .any(|window| window == SHELL_PREFIX),
                )
            }
        })
        .sum()
}

#[test]
fn shell_script_source_census_has_expected_population() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ignored = workspace.join(IGNORED_SIDECAR_OUTPUT);
    let actual = count_shell_files(&workspace.join("crates"), &ignored)
        + count_shell_files(&workspace.join("src-tauri"), &ignored);
    assert!(actual >= MIN_SHELL_FILE_POPULATION);
    assert_eq!(actual, EXPECTED_SHELL_FILE_COUNT);
}
