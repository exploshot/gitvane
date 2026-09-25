#![allow(dead_code)]
mod common;

use common::{gv_in, json_in, AUTHOR, EMAIL};
use std::fs;
use std::path::Path;
use std::process::Command;

const SHARED_FILE: &str = "shared.txt";
const BASE_MESSAGE: &str = "base";
const OURS_MESSAGE: &str = "ours";
const THEIRS_MESSAGE: &str = "theirs";
const OURS_CONTENT: &str = "our-change\n";
const THEIRS_CONTENT: &str = "their-change\n";
const OURS_BRANCH: &str = "ours-branch";
const THEIRS_BRANCH: &str = "theirs-branch";
const UNRELATED_FILE: &str = "unrelated.txt";

struct ConflictFixture {
    temp: tempfile::TempDir,
    path: std::path::PathBuf,
    repo: git2::Repository,
}

fn signature() -> git2::Signature<'static> {
    git2::Signature::now(AUTHOR, EMAIL).unwrap()
}

fn commit_file(
    repo: &git2::Repository,
    path: &Path,
    file: &str,
    content: &str,
    message: &str,
    parent: git2::Oid,
) -> git2::Oid {
    fs::write(path.join(file), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(file)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = signature();
    let parent_commit = repo.find_commit(parent).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent_commit]).unwrap()
}

fn build() -> ConflictFixture {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    fs::write(path.join(SHARED_FILE), "base\n").unwrap();
    fs::write(path.join(UNRELATED_FILE), "unrelated\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(SHARED_FILE)).unwrap();
    index.add_path(Path::new(UNRELATED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = signature();
    let base = repo.commit(Some("HEAD"), &signature, &signature, BASE_MESSAGE, &tree, &[]).unwrap();
    let base_commit = repo.find_commit(base).unwrap();

    repo.branch(THEIRS_BRANCH, &base_commit, false).unwrap();
    repo.branch(OURS_BRANCH, &base_commit, false).unwrap();

    repo.set_head(&format!("refs/heads/{THEIRS_BRANCH}")).unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repo.checkout_head(Some(&mut checkout)).unwrap();
    let theirs_tip = commit_file(&repo, &path, SHARED_FILE, THEIRS_CONTENT, THEIRS_MESSAGE, base);

    repo.set_head(&format!("refs/heads/{OURS_BRANCH}")).unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repo.checkout_head(Some(&mut checkout)).unwrap();
    commit_file(&repo, &path, SHARED_FILE, OURS_CONTENT, OURS_MESSAGE, base);

    let annotated = repo.find_annotated_commit(theirs_tip).unwrap();
    repo.merge(&[&annotated], None, None).unwrap();
    drop(annotated);
    drop(base_commit);
    drop(tree);

    ConflictFixture { temp, path, repo }
}

fn conflict_count(repo: &git2::Repository) -> usize {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.conflicts().unwrap().count()
}

#[test]
fn conflicts_list_reports_exactly_the_conflicted_path() {
    let fixture = build();
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "conflicts.list", "mergeConflicts");
    let conflicts = reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["path"], SHARED_FILE);
}

#[test]
fn conflicts_list_prints_human_readable_table() {
    let fixture = build();
    let output = gv_in(&fixture.path, ["conflicts", "list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(SHARED_FILE), "{stdout}");
}

#[test]
fn conflicts_list_paths_match_git_from_subdirectory_for_both_relative_paths_settings() {
    let fixture = build();
    let nested = fixture.path.join("sub");
    fs::create_dir_all(&nested).unwrap();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    assert_eq!(expected_conflicts, 1);

    for relative_paths in [true, false] {
        fixture.repo.config().unwrap().set_bool("status.relativePaths", relative_paths).unwrap();
        let stock =
            Command::new("git").current_dir(&nested).args(["status", "--short"]).output().unwrap();
        assert_eq!(stock.status.code(), Some(0));
        let stock_text = String::from_utf8(stock.stdout).unwrap();
        let conflict_paths: Vec<_> =
            stock_text.lines().filter_map(|line| line.strip_prefix("UU ")).collect();
        assert_eq!(conflict_paths.len(), expected_conflicts);

        let human = Command::new(env!("CARGO_BIN_EXE_gv"))
            .current_dir(&nested)
            .args(["conflicts", "list"])
            .output()
            .unwrap();
        assert_eq!(human.status.code(), Some(0));
        let human_text = String::from_utf8(human.stdout).unwrap();
        let human_paths: Vec<_> = human_text.lines().skip(2).collect();
        assert_eq!(human_paths, conflict_paths);

        let json = Command::new(env!("CARGO_BIN_EXE_gv"))
            .current_dir(&nested)
            .args(["conflicts", "list", "--json"])
            .output()
            .unwrap();
        assert_eq!(json.status.code(), Some(0));
        let reply: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        let conflicts = reply["result"]["data"].as_array().unwrap();
        assert_eq!(conflicts.len(), conflict_paths.len());
        assert_eq!(conflicts[0]["path"], SHARED_FILE);
    }
}

#[test]
fn conflicts_resolve_rejects_missing_choice() {
    let fixture = build();
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "resolve", SHARED_FILE]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn conflicts_resolve_rejects_both_ours_and_theirs() {
    let fixture = build();
    let (exit, reply) =
        json_in(&fixture.path, ["conflicts", "resolve", SHARED_FILE, "--ours", "--theirs"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn conflicts_resolve_ours_clears_conflict_and_keeps_our_content() {
    let fixture = build();
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "resolve", SHARED_FILE, "--ours"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "conflicts.resolve", "resolveConflicts");
    assert_eq!(conflict_count(&fixture.repo), 0);
    let content = fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap();
    assert_eq!(content, OURS_CONTENT);
}

#[test]
fn conflicts_resolve_theirs_clears_conflict_and_keeps_their_content() {
    let fixture = build();
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "resolve", SHARED_FILE, "--theirs"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "conflicts.resolve", "resolveConflicts");
    assert_eq!(conflict_count(&fixture.repo), 0);
    let content = fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap();
    assert_eq!(content, THEIRS_CONTENT);
}

#[test]
fn conflicts_resolve_path_is_relative_to_the_invocation_directory() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    let nested = fixture.path.join("docs");
    fs::create_dir_all(&nested).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .args(["conflicts", "resolve", "../shared.txt", "--ours", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "conflicts.resolve", "resolveConflicts");
    assert_eq!(conflict_count(&fixture.repo), 0);
    assert_eq!(fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap(), OURS_CONTENT);
}

#[test]
fn conflicts_resolve_refuses_path_with_no_conflict() {
    let fixture = build();
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "resolve", UNRELATED_FILE, "--ours"]);
    assert_eq!(exit, 5);
    common::assert_failure(&reply, "conflict", "conflict");
}

#[test]
fn conflicts_resolve_prints_human_readable_text() {
    let fixture = build();
    let output = gv_in(&fixture.path, ["conflicts", "resolve", SHARED_FILE, "--ours"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, format!("Resolved {SHARED_FILE}\n"));
}
