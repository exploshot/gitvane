use crate::common;

#[allow(dead_code)]
#[path = "../src/conflicts/index_paths.rs"]
mod index_paths;

use std::path::Path;

use common::{bare_remote::BareRemoteFixture, commit_all, write_file};
use git2::{Index, Oid, Repository};
use shared_errors::Error;
use shared_types::RevertRequest;

const CONFLICT_PATHS: [&str; 2] = ["a.txt", "z.txt"];
const BASE_CONTENT: &str = "base\n";
const LEFT_CONTENT: &str = "left\n";
const RIGHT_CONTENT: &str = "right\n";
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const USER_NAME: &str = "Conflict Path Tester";
const USER_EMAIL: &str = "conflict-paths@example.test";
const MAINLINE_PARENT: u32 = 1;
const CONFLICT_OPERATION: &str = "test_conflicted_index_paths";

#[test]
fn empty_index_has_no_conflicted_paths() {
    let index = Index::new().expect("new index");
    let paths = index_paths::conflicted_index_paths(&index, CONFLICT_OPERATION)
        .expect("collect empty index");
    assert!(paths.is_empty());
}

fn commit_paths(repo: &Repository, content: &str, parent: Oid) -> Oid {
    let workdir = repo.workdir().expect("workdir");
    let mut index = repo.index().expect("index");
    for path in CONFLICT_PATHS {
        write_file(workdir, path, content);
        index.add_path(Path::new(path)).expect("stage path");
    }
    index.write().expect("write index");
    commit_all(repo, content, Some(parent))
}

#[test]
fn revert_reports_each_conflicted_path_in_sorted_order() {
    let fixture = BareRemoteFixture::new("conflicted-index-paths");
    let repo = &fixture.local;
    let mut config = repo.config().expect("config");
    config.set_str(USER_NAME_KEY, USER_NAME).expect("set user name");
    config.set_str(USER_EMAIL_KEY, USER_EMAIL).expect("set user email");

    let initial = repo.head().expect("head").target().expect("head target");
    let base = commit_paths(repo, BASE_CONTENT, initial);
    let left = commit_paths(repo, LEFT_CONTENT, base);
    let right = commit_paths(repo, RIGHT_CONTENT, left);

    let left_commit = repo.find_commit(left).expect("left commit");
    let right_commit = repo.find_commit(right).expect("right commit");
    let index = repo.revert_commit(&left_commit, &right_commit, 0, None).expect("revert index");
    let population = index.conflicts().expect("index conflicts").count();
    assert!(population > 0);
    assert_eq!(population, CONFLICT_PATHS.len());
    let first_conflict = index
        .conflicts()
        .expect("index conflicts")
        .next()
        .expect("first conflict")
        .expect("read first conflict");
    let first_side =
        index_paths::first_conflict_side_entry(&first_conflict).expect("first conflict has a side");
    assert_eq!(first_side.path, CONFLICT_PATHS[0].as_bytes());
    let collected = index_paths::conflicted_index_paths(&index, CONFLICT_OPERATION)
        .expect("collect conflicted paths");
    assert_eq!(collected.len(), population);
    assert_eq!(collected.iter().map(String::as_str).collect::<Vec<_>>(), CONFLICT_PATHS);

    let path = repo.workdir().expect("workdir").to_str().expect("UTF-8 workdir");
    let request = RevertRequest {
        commit_oid: left.to_string(),
        mainline_parent_index: Some(MAINLINE_PARENT),
    };
    let result =
        git_engine::revert_commit(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited);
    let Error::RevertConflict { paths, .. } = result.expect_err("revert must conflict") else {
        panic!("expected revert conflict");
    };
    assert_eq!(paths.len(), population);
    assert_eq!(paths.iter().map(String::as_str).collect::<Vec<_>>(), CONFLICT_PATHS);
}
