use test_support::ScratchRepo as Fixture;

use std::path::PathBuf;
use std::process;

use crate::common::merge_conflict_repository;

use shared_types::{ConflictResolution, ConflictResolutionChoice};
use test_support::write_file;

const EXPECTED_CONFLICT_COUNT: usize = 1;
const CONFLICT_PATH: &str = "foo[ab].txt";
const UNTOUCHED_PATH: &str = "fooa.txt";
const BASE_CONFLICT_CONTENT: &str = "shared\n";
const BASE_UNTOUCHED_CONTENT: &str = "tracked\n";
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";
const USER_EDIT_CONTENT: &[u8] = b"user edits must survive\n";

fn scratch_repo_path() -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-engine-git-test-conflicts-pathspec-{}", process::id()));
    path
}

fn build_fixture() -> Fixture {
    let path = scratch_repo_path();
    let repo = merge_conflict_repository(
        &path,
        &[
            [CONFLICT_PATH, BASE_CONFLICT_CONTENT, OURS_CONTENT, THEIRS_CONTENT],
            [
                UNTOUCHED_PATH,
                BASE_UNTOUCHED_CONTENT,
                BASE_UNTOUCHED_CONTENT,
                BASE_UNTOUCHED_CONTENT,
            ],
        ],
    );
    Fixture { path, repo }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

#[test]
fn resolve_merge_conflicts_treats_metacharacters_as_literal() {
    let fixture = build_fixture();
    let conflicts =
        engine_git::get_merge_conflicts(repo_path(&fixture)).expect("conflicts must enumerate");
    let conflict_population = conflicts.len();
    assert!(conflict_population >= 1, "expected at least one conflict, got {conflict_population}");
    assert_eq!(conflict_population, EXPECTED_CONFLICT_COUNT, "unexpected conflict count");
    let conflict = conflicts.into_iter().next().expect("fixture conflict must be present");
    assert_eq!(conflict.path, CONFLICT_PATH, "fixture must conflict at the literal path");

    write_file(&fixture.path, UNTOUCHED_PATH, USER_EDIT_CONTENT);
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    engine_git::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("literal path resolution must succeed");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear index conflict stages");

    let resolved_content =
        std::fs::read(fixture.path.join(CONFLICT_PATH)).expect("resolved file must be readable");
    assert_eq!(resolved_content, OURS_CONTENT.as_bytes(), "conflicted file must use ours");

    let untouched_content =
        std::fs::read(fixture.path.join(UNTOUCHED_PATH)).expect("untouched file must be readable");
    assert_eq!(untouched_content, USER_EDIT_CONTENT, "unrelated user edits must remain unchanged");
}
