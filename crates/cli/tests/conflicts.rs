use crate::common;

use common::{AUTHOR, EMAIL, gv_in, json_in};
use std::fs;
use std::path::Path;
use std::process::Command;

const SHARED_FILE: &str = "shared.txt";
const SECOND_CONFLICT_FILE: &str = "second.txt";
const THIRD_CONFLICT_FILE: &str = "third.txt";
const FOURTH_CONFLICT_FILE: &str = "fourth.txt";
const FIFTH_CONFLICT_FILE: &str = "fifth.txt";
const BASE_MESSAGE: &str = "base";
const OURS_MESSAGE: &str = "ours";
const THEIRS_MESSAGE: &str = "theirs";
const OURS_CONTENT: &str = "our-change\n";
const THEIRS_CONTENT: &str = "their-change\n";
const OURS_BRANCH: &str = "ours-branch";
const THEIRS_BRANCH: &str = "theirs-branch";
const UNRELATED_FILE: &str = "unrelated.txt";
const LARGE_LINE_COUNT: usize = 600;
const MAX_JSON_EXPANSION_FACTOR: usize = 3;
const AGGREGATE_CONFLICT_SIDE_BYTES: usize = 1024 * 1024;
const AGGREGATE_CONFLICT_THEIRS_BYTE: u8 = 1;
const CONFLICT_LIST_CONTENT_LIMIT_BYTES: usize = 8 * 1024 * 1024;
const DIFF3_CONFLICT: &str =
    "<<<<<<< ours\nour-change\n||||||| base\nbase\n=======\ntheir-change\n>>>>>>> theirs\n";
const TWO_HUNK_CONFLICT: &str = "<<<<<<< ours\nfirst ours\n=======\nfirst theirs\n>>>>>>> theirs\nshared\n<<<<<<< ours\nsecond ours\n=======\nsecond theirs\n>>>>>>> theirs\n";
const BINARY_CONFLICT: &[u8] = b"<<<<<<< ours\n\xff\n=======\n\xfe\n>>>>>>> theirs\n";

struct ConflictFixture {
    _temp: tempfile::TempDir,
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
    content: &[u8],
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
    build_with_contents(OURS_CONTENT.as_bytes(), THEIRS_CONTENT.as_bytes())
}

fn build_with_contents(ours_content: &[u8], theirs_content: &[u8]) -> ConflictFixture {
    build_with_conflicts(&[(SHARED_FILE, ours_content, theirs_content)])
}

fn build_with_conflicts(files: &[(&str, &[u8], &[u8])]) -> ConflictFixture {
    assert!(!files.is_empty());
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    fs::write(path.join(UNRELATED_FILE), "unrelated\n").unwrap();
    let mut index = repo.index().unwrap();
    for (file, _, _) in files {
        fs::write(path.join(*file), "base\n").unwrap();
        index.add_path(Path::new(*file)).unwrap();
    }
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
    let mut theirs_tip = base;
    for (file, _, theirs_content) in files {
        theirs_tip = commit_file(&repo, &path, file, theirs_content, THEIRS_MESSAGE, theirs_tip);
    }

    repo.set_head(&format!("refs/heads/{OURS_BRANCH}")).unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repo.checkout_head(Some(&mut checkout)).unwrap();
    let mut ours_tip = base;
    for (file, ours_content, _) in files {
        ours_tip = commit_file(&repo, &path, file, ours_content, OURS_MESSAGE, ours_tip);
    }

    let annotated = repo.find_annotated_commit(theirs_tip).unwrap();
    repo.merge(&[&annotated], None, None).unwrap();
    drop(annotated);
    drop(base_commit);
    drop(tree);

    ConflictFixture { _temp: temp, path, repo }
}

fn conflict_count(repo: &git2::Repository) -> usize {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.conflicts().unwrap().count()
}

#[test]
fn conflicts_list_reports_exactly_the_conflicted_path() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "conflicts.list", "mergeConflicts");
    let conflicts = reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), expected_conflicts);
    assert_eq!(conflicts[0]["path"], SHARED_FILE);
}

#[test]
fn conflicts_list_json_renders_utf8_sides_and_hunks_as_text() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "conflicts.list", "mergeConflicts");
    let conflicts = reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), expected_conflicts);
    let conflict = &conflicts[0];
    for (side, expected) in
        [("ancestor", "base\n"), ("ours", OURS_CONTENT), ("theirs", THEIRS_CONTENT)]
    {
        assert_eq!(conflict[side]["content"], expected);
        assert!(conflict[side].get("encoding").is_none());
        assert!(conflict[side]["oid"].is_string());
        assert!(conflict[side]["mode"].is_number());
    }
    let hunks = conflict["hunks"].as_array().unwrap();
    assert!(!hunks.is_empty());
    assert_eq!(hunks[0]["ours"], OURS_CONTENT);
    assert_eq!(hunks[0]["theirs"], THEIRS_CONTENT);
    assert!(hunks[0].get("oursEncoding").is_none());
    assert!(hunks[0].get("theirsEncoding").is_none());
}

#[test]
fn conflicts_list_json_marks_non_utf8_sides_as_base64() {
    let fixture = build_with_contents(b"\xff", b"\xfe");
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0);
    common::assert_success(&reply, "conflicts.list", "mergeConflicts");
    let conflicts = reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), expected_conflicts);
    let conflict = &conflicts[0];
    assert_eq!(conflict["ancestor"]["content"], "base\n");
    assert!(conflict["ancestor"].get("encoding").is_none());
    assert_eq!(conflict["ours"]["content"], "/w==");
    assert_eq!(conflict["ours"]["encoding"], "base64");
    assert_eq!(conflict["theirs"]["content"], "/g==");
    assert_eq!(conflict["theirs"]["encoding"], "base64");
}

#[test]
fn conflicts_list_json_size_tracks_source_text() {
    let ours = format!("{}\n", "ours line\n".repeat(LARGE_LINE_COUNT));
    let theirs = format!("{}\n", "theirs line\n".repeat(LARGE_LINE_COUNT));
    let fixture = build_with_contents(ours.as_bytes(), theirs.as_bytes());
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    let output = gv_in(&fixture.path, ["--json", "conflicts", "list"]);
    assert!(output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "conflicts.list", "mergeConflicts");
    let conflicts = reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), expected_conflicts);
    assert_eq!(conflicts[0]["ours"]["content"], ours);
    assert_eq!(conflicts[0]["theirs"]["content"], theirs);
    assert!(output.stdout.len() < (ours.len() + theirs.len()) * MAX_JSON_EXPANSION_FACTOR);
}

#[test]
fn conflicts_list_refuses_aggregate_conflict_content_above_limit() {
    let ours = vec![u8::MIN; AGGREGATE_CONFLICT_SIDE_BYTES];
    let theirs = vec![AGGREGATE_CONFLICT_THEIRS_BYTE; AGGREGATE_CONFLICT_SIDE_BYTES];
    let fixture = build_with_conflicts(&[
        (SHARED_FILE, &ours, &theirs),
        (SECOND_CONFLICT_FILE, &ours, &theirs),
        (THIRD_CONFLICT_FILE, &ours, &theirs),
        (FOURTH_CONFLICT_FILE, &ours, &theirs),
        (FIFTH_CONFLICT_FILE, &ours, &theirs),
    ]);
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    assert!(expected_conflicts * (ours.len() + theirs.len()) > CONFLICT_LIST_CONTENT_LIMIT_BYTES);

    let output = gv_in(&fixture.path, ["--json", "conflicts", "list"]);
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(event["event"], "slowGitJob");
    }
    let exit = output.status.code().unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(exit, 4);
    common::assert_failure(&reply, "output_limit_exceeded", "refused");
}

#[test]
fn conflicts_list_prints_human_readable_table() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert!(expected_conflicts > 0);
    let output = gv_in(&fixture.path, ["conflicts", "list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(SHARED_FILE), "{stdout}");
    assert!(stdout.contains("HUNKS"), "{stdout}");
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0);
    let conflicts = reply["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), expected_conflicts);
    let hunk_count = conflicts[0]["hunks"].as_array().unwrap().len();
    assert!(hunk_count > 0);
    assert!(stdout.lines().nth(2).unwrap().ends_with(hunk_count.to_string().as_str()));
    assert!(stdout.contains(&format!("Hunk 1 ({SHARED_FILE})\n")), "{stdout}");
    assert!(stdout.contains("  ours:\n    our-change\n"), "{stdout}");
    assert!(stdout.contains("  theirs:\n    their-change\n"), "{stdout}");
}

#[test]
fn conflicts_list_prints_base_when_the_hunk_has_an_ancestor() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert_eq!(expected_conflicts, 1);
    fs::write(fixture.path.join(SHARED_FILE), DIFF3_CONFLICT).unwrap();

    let output = gv_in(&fixture.path, ["conflicts", "list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout
            .contains("  ours:\n    our-change\n  base:\n    base\n  theirs:\n    their-change\n"),
        "{stdout}"
    );
}

#[test]
fn conflicts_list_prints_each_hunk_in_order() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert_eq!(expected_conflicts, 1);
    fs::write(fixture.path.join(SHARED_FILE), TWO_HUNK_CONFLICT).unwrap();

    let output = gv_in(&fixture.path, ["conflicts", "list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.lines().nth(2).unwrap().ends_with('2'), "{stdout}");
    let first = stdout.find("Hunk 1 (shared.txt)\n  ours:\n    first ours\n").unwrap();
    let second = stdout.find("Hunk 2 (shared.txt)\n  ours:\n    second ours\n").unwrap();
    assert!(first < second, "{stdout}");
    assert!(stdout.contains("  theirs:\n    first theirs\n"), "{stdout}");
    assert!(stdout.contains("  theirs:\n    second theirs\n"), "{stdout}");
}

#[test]
fn conflicts_list_prints_non_utf8_hunk_bytes_as_base64() {
    let fixture = build();
    let expected_conflicts = conflict_count(&fixture.repo);
    assert_eq!(expected_conflicts, 1);
    fs::write(fixture.path.join(SHARED_FILE), BINARY_CONFLICT).unwrap();

    let output = gv_in(&fixture.path, ["conflicts", "list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("  ours (base64): /wo=\n"), "{stdout}");
    assert!(stdout.contains("  theirs (base64): /go=\n"), "{stdout}");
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
        let human_paths: Vec<_> = human_text
            .lines()
            .skip(2)
            .take(expected_conflicts)
            .map(|row| row.rsplit_once("  ").unwrap().0)
            .collect();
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

fn resolve_path_reported_by_list(
    choice: &str,
    expected_content: &str,
    subdirectory: bool,
    select_repo: bool,
    relative_paths: bool,
    dot_prefix: bool,
) {
    let fixture = build();
    assert_eq!(conflict_count(&fixture.repo), 1);
    fixture.repo.config().unwrap().set_bool("status.relativePaths", relative_paths).unwrap();
    let directory = if subdirectory {
        let directory = fixture.path.join("docs");
        fs::create_dir_all(&directory).unwrap();
        directory
    } else {
        fixture.path.clone()
    };
    let mut list = Command::new(env!("CARGO_BIN_EXE_gv"));
    list.current_dir(&directory);
    if select_repo {
        list.arg("--repo").arg(&fixture.path);
    }
    let output = list.args(["conflicts", "list"]).output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    let listed_path = text.lines().nth(2).unwrap().rsplit_once("  ").unwrap().0;
    let expected_path = if subdirectory && relative_paths { "../shared.txt" } else { SHARED_FILE };
    assert_eq!(listed_path, expected_path);
    let path = if dot_prefix { format!("./{listed_path}") } else { listed_path.to_owned() };

    let mut resolve = Command::new(env!("CARGO_BIN_EXE_gv"));
    resolve.current_dir(&directory);
    if select_repo {
        resolve.arg("--repo").arg(&fixture.path);
    }
    let output = resolve.args(["--json", "conflicts", "resolve", &path, choice]).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "conflicts.resolve", "resolveConflicts");
    assert_eq!(conflict_count(&fixture.repo), 0);
    assert_eq!(fs::read_to_string(fixture.path.join(SHARED_FILE)).unwrap(), expected_content);
}

#[test]
fn conflicts_resolve_ours_accepts_listed_paths_from_root_and_subdirectory() {
    for (subdirectory, select_repo, relative_paths, dot_prefix) in [
        (false, false, true, false),
        (false, false, true, true),
        (true, false, true, false),
        (true, false, false, true),
        (true, true, true, true),
        (true, true, false, false),
    ] {
        resolve_path_reported_by_list(
            "--ours",
            OURS_CONTENT,
            subdirectory,
            select_repo,
            relative_paths,
            dot_prefix,
        );
    }
}

#[test]
fn conflicts_resolve_theirs_accepts_listed_paths_from_root_and_subdirectory() {
    for (subdirectory, select_repo, relative_paths, dot_prefix) in [
        (false, false, true, false),
        (false, false, true, true),
        (true, false, true, false),
        (true, false, false, true),
        (true, true, true, true),
        (true, true, false, false),
    ] {
        resolve_path_reported_by_list(
            "--theirs",
            THEIRS_CONTENT,
            subdirectory,
            select_repo,
            relative_paths,
            dot_prefix,
        );
    }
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
