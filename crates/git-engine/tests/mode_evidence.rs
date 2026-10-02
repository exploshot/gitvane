#![cfg(unix)]

use crate::common;

use std::os::unix::fs::{PermissionsExt, symlink};

use common::commit_all;
use git2::Repository;
use shared_errors::Error;

const FILE: &str = "script.sh";
const MISSING: &str = "missing.sh";
const INITIAL_CONTENT: &str = "#!/bin/sh\necho initial\n";
const CHANGED_CONTENT: &str = "#!/bin/sh\necho changed\n";
const REGULAR_MODE: u32 = 0o644;
const EXECUTABLE_MODE: u32 = 0o755;

fn stage(repo: &Repository) {
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new(FILE)).expect("stage file");
    index.write().expect("write index");
}

#[test]
fn proves_only_an_exact_regular_file_mode_transition() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let file = directory.path().join(FILE);
    std::fs::write(&file, INITIAL_CONTENT).expect("initial file");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(REGULAR_MODE))
        .expect("regular mode");
    stage(&repository);
    let base = commit_all(&repository, "base", None);

    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("executable mode");
    stage(&repository);
    let executable = commit_all(&repository, "executable", Some(base));
    let repository_path = directory.path().to_str().expect("UTF-8 repository path");

    assert!(
        git_engine::is_mode_only_change(
            repository_path,
            &base.to_string(),
            &executable.to_string(),
            FILE,
        )
        .expect("mode-only proof")
    );
    assert!(
        !git_engine::is_mode_only_change(
            repository_path,
            &executable.to_string(),
            &executable.to_string(),
            FILE,
        )
        .expect("unchanged proof")
    );
    assert!(
        !git_engine::is_mode_only_change(
            repository_path,
            &base.to_string(),
            &executable.to_string(),
            MISSING,
        )
        .expect("missing proof")
    );

    std::fs::write(&file, CHANGED_CONTENT).expect("changed file");
    stage(&repository);
    let content_changed = commit_all(&repository, "content changed", Some(executable));
    assert!(
        !git_engine::is_mode_only_change(
            repository_path,
            &base.to_string(),
            &content_changed.to_string(),
            FILE,
        )
        .expect("content-change proof")
    );

    std::fs::remove_file(&file).expect("remove regular file");
    symlink("other-target", &file).expect("symlink replacement");
    stage(&repository);
    let type_changed = commit_all(&repository, "type changed", Some(content_changed));
    assert!(
        !git_engine::is_mode_only_change(
            repository_path,
            &executable.to_string(),
            &type_changed.to_string(),
            FILE,
        )
        .expect("type-change proof")
    );

    let invalid = git_engine::is_mode_only_change(
        repository_path,
        &base.to_string(),
        &executable.to_string(),
        "../outside.sh",
    );
    assert!(matches!(invalid, Err(Error::Validation { .. })));
}
