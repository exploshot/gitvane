use gitvane_core::model_providers::resolve_cli_in;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[test]
fn resolver_requires_an_absolute_executable_regular_file() {
    let fixture = tempfile::tempdir().expect("fixture");
    let directory = fixture.path().join("bin");
    let fallback_directory = fixture.path().join("fallback");
    fs::create_dir(&directory).expect("bin directory");
    fs::create_dir(&fallback_directory).expect("fallback directory");
    let program = directory.join("codex");
    let fallback = fallback_directory.join("codex");
    fs::write(&program, b"#!/bin/sh\n").expect("program");
    fs::write(&fallback, b"#!/bin/sh\n").expect("fallback");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).expect("nonexecutable");
    fs::set_permissions(&fallback, fs::Permissions::from_mode(0o755)).expect("fallback executable");
    let directories = vec![PathBuf::from("relative"), directory.clone(), fallback_directory];
    assert_eq!(directories.len(), 3);
    assert_eq!(resolve_cli_in("codex", &directories), Some(fallback.clone()));
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    assert_eq!(resolve_cli_in("codex", &directories), Some(program.clone()));
    assert_eq!(resolve_cli_in("../codex", &directories), None);
    fs::remove_file(&fallback).expect("remove fallback");
    fs::remove_file(&program).expect("remove executable");
    fs::create_dir(&program).expect("directory in executable position");
    assert_eq!(resolve_cli_in("codex", &directories), None);
}
