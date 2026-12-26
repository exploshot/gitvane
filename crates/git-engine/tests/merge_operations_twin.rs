#![cfg(unix)]

use std::fs;
use std::path::Path;

use git_engine::{
    CreateLocalPullRequestRequest, GitEnvironmentPolicy, LocalCheckVerdict, LocalMergeGate,
    LocalMergeStrategy, LocalPullRequestId, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest, MergeStatus, StructuralPolicy, abort_cherry_pick, abort_merge,
    abort_revert, cherry_pick_commits, continue_cherry_pick, continue_merge, continue_revert,
    create_local_pull_request, merge_local_pull_request_with_rendezvous, revert_commit,
    skip_cherry_pick, start_fast_forward_merge, start_merge,
};
use git2::Repository;
use shared_types::RevertRequest;

use crate::common::git_twin::{
    TwinRepos, apply_fixed_environment, assert_child_succeeded, assert_commits_match,
    assert_index_matches, assert_refs_match, assert_state_files_match, assert_worktree_matches,
    real_git, real_git_output, spawn_gitvane_child,
};
use crate::common::script_fixture::write_executable;

fn isolated_child() -> bool {
    const MARKER: &str = "GITVANE_MERGE_OPERATIONS_ISOLATED_TWIN";
    let thread = std::thread::current();
    let test = thread.name().expect("named test thread");
    if let Ok(selected) = std::env::var(MARKER) {
        assert_eq!(selected, test);
        return false;
    }
    assert_child_succeeded(&spawn_gitvane_child(MARKER, test, test));
    true
}

fn assert_all_cases_succeed(marker_env: &str, cases: &[&str], exact_test_path: &str) {
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let output = spawn_gitvane_child(marker_env, case, exact_test_path);
            (!output.status.success()).then(|| {
                format!(
                    "{case}:\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            })
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases failed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n---\n")
    );
}

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
    real_git(path, &["config", "core.editor", "true"]);
}

fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

fn assert_complete(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
    assert_state_files_match(twin);
    let left = Repository::open(&twin.gitvane_path).expect("open gitvane twin");
    let right = Repository::open(&twin.git_path).expect("open git twin");
    assert_eq!(
        left.head().expect("gitvane head").target(),
        right.head().expect("git head").target()
    );
}

const MERGE_CHILD: &str = "GITVANE_MERGE_OPS_TWIN_CASE";
const MERGE_TEST: &str = "merge_operations_twin::merge_lifecycle_matches_stock_git";
const MERGE_CASES: &[&str] = &[
    "fast-forward",
    "no-ff",
    "ff-only-diverged",
    "up-to-date",
    "true-merge",
    "with-message",
    "local-changes-block",
    "hook-refuses-pre-merge",
];

fn merge_fixture(path: &Path, case: &str) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    if case == "up-to-date" {
        return;
    }
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "feature", "topic\n", "topic change");
    real_git(path, &["checkout", "-q", "main"]);
    if case != "fast-forward" {
        commit_file(path, "other", "main\n", "main change");
    }
    if case == "local-changes-block" {
        fs::write(path.join("feature"), "untracked\n").expect("untracked blocker");
    }
    if case == "hook-refuses-pre-merge" {
        real_git(path, &["config", "core.hooksPath", ".git/hooks"]);
        write_executable(&path.join(".git/hooks/pre-merge-commit"), "#!/bin/sh\nexit 1\n");
    }
}

#[test]
fn merge_lifecycle_matches_stock_git() {
    let Ok(case) = std::env::var(MERGE_CHILD) else {
        assert_all_cases_succeed(MERGE_CHILD, MERGE_CASES, MERGE_TEST);
        return;
    };
    assert!(MERGE_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("merge-ops-{case}"));
    merge_fixture(&twin.gitvane_path, &case);
    merge_fixture(&twin.git_path, &case);
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let message = if case == "with-message" { Some("custom merge message\n") } else { None };
    let control_args: Vec<&str> = match case.as_str() {
        "ff-only-diverged" => vec!["merge", "--ff-only", "topic"],
        "no-ff" => vec!["merge", "--no-ff", "-m", "Merge branch 'topic'", "topic"],
        "with-message" => vec!["merge", "-m", "custom merge message", "topic"],
        _ => vec!["merge", "topic"],
    };
    let control = real_git_output(&twin.git_path, &control_args);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    let result = match case.as_str() {
        "ff-only-diverged" => start_fast_forward_merge(
            path,
            "topic",
            None,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        ),
        "no-ff" => start_merge(
            path,
            "topic",
            true,
            None,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        ),
        _ => start_merge(
            path,
            "topic",
            false,
            message,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        ),
    };
    assert_eq!(
        result.is_ok() && control.status.success(),
        control.status.success(),
        "{case}: gitvane={result:?} control succeeded={}",
        control.status.success()
    );
    match case.as_str() {
        "up-to-date" => {
            assert!(matches!(result.expect("up to date merge").status, MergeStatus::UpToDate));
            assert_eq!(before, real_git(&twin.git_path, &["rev-parse", "HEAD"]));
        }
        "ff-only-diverged" | "local-changes-block" | "hook-refuses-pre-merge" => {
            assert!(result.is_err(), "{case} must refuse");
            assert_eq!(before, real_git(&twin.git_path, &["rev-parse", "HEAD"]));
        }
        _ => {
            let outcome = result.expect("merge succeeds");
            assert_ne!(before, outcome.head_oid);
            let git_head = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
            assert_eq!(outcome.head_oid, git_head);
            if case != "fast-forward" {
                assert_commits_match(
                    &twin,
                    git2::Oid::from_str(&outcome.head_oid).expect("parse gitvane head"),
                    git2::Oid::from_str(&git_head).expect("parse git head"),
                );
            }
        }
    }
    assert_complete(&twin);
}

const MERGE_CONFLICT_CHILD: &str = "GITVANE_MERGE_CONFLICT_TWIN_CASE";
const MERGE_CONFLICT_TEST: &str = "merge_operations_twin::merge_conflict_both_ways_match_stock_git";
const MERGE_CONFLICT_CASES: &[&str] =
    &["continue-us-git", "continue-git-us", "abort-us-git", "abort-git-us"];

fn conflict_fixture(path: &Path) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    commit_file(path, "file", "main\n", "main change");
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "file", "topic\n", "topic change");
    real_git(path, &["checkout", "-q", "main"]);
}

#[test]
fn merge_conflict_both_ways_match_stock_git() {
    let Ok(case) = std::env::var(MERGE_CONFLICT_CHILD) else {
        assert_all_cases_succeed(MERGE_CONFLICT_CHILD, MERGE_CONFLICT_CASES, MERGE_CONFLICT_TEST);
        return;
    };
    assert!(MERGE_CONFLICT_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("merge-conflict-{case}"));
    conflict_fixture(&twin.gitvane_path);
    conflict_fixture(&twin.git_path);
    let start_gitvane = !case.ends_with("git-us");
    assert!(!real_git_output(&twin.git_path, &["merge", "topic"]).status.success());
    if start_gitvane {
        let path = twin.gitvane_path.to_str().expect("utf8 path");
        let result = start_merge(
            path,
            "topic",
            false,
            None,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .expect("conflicted merge still returns an outcome");
        assert!(matches!(result.status, MergeStatus::Conflicted));
    } else {
        assert!(!real_git_output(&twin.gitvane_path, &["merge", "topic"]).status.success());
    }
    assert_complete(&twin);
    if case.contains("continue") {
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join("file"), "resolved\n").expect("resolve conflict");
            real_git(path, &["add", "file"]);
        }
        // NGG-4248: continue_merge must match `git merge --continue`.
        real_git(&twin.git_path, &["merge", "--continue"]);
        if start_gitvane {
            continue_merge(
                twin.gitvane_path.to_str().expect("utf8 path"),
                None,
                GitEnvironmentPolicy::HonourCaller,
                StructuralPolicy::Disabled,
            )
            .expect("continue merge");
        } else {
            real_git(&twin.gitvane_path, &["merge", "--continue"]);
        }
        let gitvane_head = real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]);
        let git_head = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
        assert_commits_match(
            &twin,
            git2::Oid::from_str(&gitvane_head).expect("parse gitvane head"),
            git2::Oid::from_str(&git_head).expect("parse git head"),
        );
    } else {
        real_git(&twin.git_path, &["merge", "--abort"]);
        if start_gitvane {
            abort_merge(
                twin.gitvane_path.to_str().expect("utf8 path"),
                GitEnvironmentPolicy::HonourCaller,
            )
            .expect("abort merge");
        } else {
            real_git(&twin.gitvane_path, &["merge", "--abort"]);
        }
    }
    assert_complete(&twin);
}

const MODE_CONTENT_CHILD: &str = "GITVANE_MERGE_MODE_CONTENT_TWIN_CASE";
const MODE_CONTENT_TEST: &str = "merge_operations_twin::merge_mode_and_content_change_cleanly";
const MODE_CONTENT_CASES: &[&str] = &["text", "driver"];

fn mode_content_fixture(path: &Path, case: &str) {
    use std::os::unix::fs::PermissionsExt;

    prepare_repository(path);
    commit_file(path, "file", "line one\nline two\nline three\n", "base");
    if case == "driver" {
        fs::write(path.join(".gitattributes"), "file merge=fixture\n").expect("attributes");
        real_git(path, &["add", "--", ".gitattributes"]);
        real_git(path, &["commit", "-qm", "attributes"]);
        real_git(path, &["config", "merge.fixture.driver", "cat %O %B >> %A"]);
    }
    real_git(path, &["branch", "topic"]);
    // theirs: mode only, content byte-identical to base.
    real_git(path, &["checkout", "-q", "topic"]);
    let mut permissions = fs::metadata(path.join("file")).expect("file metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path.join("file"), permissions).expect("chmod theirs file");
    real_git(path, &["commit", "-qam", "theirs: executable bit"]);
    real_git(path, &["checkout", "-q", "main"]);
    // ours: content only, mode unchanged from base.
    fs::write(path.join("file"), "line one changed\nline two\nline three\n")
        .expect("ours content edit");
    real_git(path, &["commit", "-qam", "ours: content change"]);
}

#[test]
fn merge_mode_and_content_change_cleanly() {
    use std::os::unix::fs::PermissionsExt;

    let Ok(case) = std::env::var(MODE_CONTENT_CHILD) else {
        assert_all_cases_succeed(MODE_CONTENT_CHILD, MODE_CONTENT_CASES, MODE_CONTENT_TEST);
        return;
    };
    assert!(MODE_CONTENT_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("merge-mode-content-{case}"));
    mode_content_fixture(&twin.gitvane_path, &case);
    mode_content_fixture(&twin.git_path, &case);
    let control = real_git_output(&twin.git_path, &["merge", "topic"]);
    assert!(control.status.success(), "control merge: {control:?}");
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    let outcome = start_merge(
        path,
        "topic",
        false,
        None,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("mode and content merge cleanly");
    assert!(matches!(outcome.status, MergeStatus::Merged), "{case}");
    let git_head = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    assert_eq!(outcome.head_oid, git_head, "{case}");
    assert_commits_match(
        &twin,
        git2::Oid::from_str(&outcome.head_oid).expect("parse gitvane head"),
        git2::Oid::from_str(&git_head).expect("parse git head"),
    );
    assert_complete(&twin);
    let mode = fs::metadata(twin.gitvane_path.join("file"))
        .expect("merged file metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755, "{case}: merge must keep theirs' executable bit");
}

const PICK_CHILD: &str = "GITVANE_PICK_TWIN_CASE";
const PICK_TEST: &str = "merge_operations_twin::cherry_pick_lifecycle_matches_stock_git";
const PICK_CASES: &[&str] =
    &["one", "three", "empty-stops", "author-kept", "encoding", "encoding-unset"];

fn pick_fixture(path: &Path, case: &str) {
    prepare_repository(path);
    commit_file(path, "base", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    match case {
        "three" => {
            commit_file(path, "a", "a\n", "a");
            commit_file(path, "b", "b\n", "b");
            commit_file(path, "c", "c\n", "c");
        }
        "empty-stops" => {
            commit_file(path, "repeat", "repeat\n", "repeat");
        }
        "author-kept" => {
            fs::write(path.join("authored"), "authored\n").expect("write fixture file");
            real_git(path, &["add", "--", "authored"]);
            let mut command = std::process::Command::new("git");
            command.arg("-C").arg(path);
            command.args(["commit", "-qm", "authored"]);
            apply_fixed_environment(&mut command);
            command
                .env("GIT_AUTHOR_NAME", "Someone Else")
                .env("GIT_AUTHOR_EMAIL", "someone-else@example.test")
                .output()
                .expect("authored commit");
        }
        "encoding" => {
            real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
            commit_file(path, "enc", "enc\n", "caf\u{e9} pick");
        }
        "encoding-unset" => {
            real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
            commit_file(path, "enc", "enc\n", "caf\u{e9} pick");
            real_git(path, &["config", "--unset", "i18n.commitEncoding"]);
        }
        _ => commit_file(path, "one", "one\n", "one"),
    }
    real_git(path, &["checkout", "-q", "main"]);
    if case == "empty-stops" {
        commit_file(path, "repeat", "repeat\n", "repeat already applied");
    }
}

#[test]
fn cherry_pick_lifecycle_matches_stock_git() {
    let Ok(case) = std::env::var(PICK_CHILD) else {
        assert_all_cases_succeed(PICK_CHILD, PICK_CASES, PICK_TEST);
        return;
    };
    assert!(PICK_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("pick-{case}"));
    pick_fixture(&twin.gitvane_path, &case);
    pick_fixture(&twin.git_path, &case);
    let topic_commits: Vec<String> =
        real_git(&twin.git_path, &["rev-list", "--reverse", "main..topic"])
            .lines()
            .map(str::to_owned)
            .collect();
    let picks: Vec<String> =
        if case == "three" { topic_commits.clone() } else { vec![topic_commits[0].clone()] };
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let mut control_args = vec!["cherry-pick".to_owned()];
    control_args.extend(picks.iter().cloned());
    let control = real_git_output(
        &twin.git_path,
        &control_args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    let result = cherry_pick_commits(path, &picks, GitEnvironmentPolicy::HonourCaller);
    match case.as_str() {
        "empty-stops" => {
            assert!(result.is_err(), "an already-applied pick must stop, not silently succeed");
            assert!(!control.status.success());
            assert_eq!(before, real_git(&twin.git_path, &["rev-parse", "HEAD"]));
        }
        _ => {
            assert_eq!(result.is_ok(), control.status.success());
            let outcome = result.expect("cherry-pick succeeds");
            assert!(outcome.conflict.is_none());
            assert_ne!(before, outcome.commit.commit_oid);
            if case == "author-kept" {
                let gitvane_author =
                    real_git(&twin.gitvane_path, &["log", "-1", "--format=%an <%ae>"]);
                assert_eq!(gitvane_author, "Someone Else <someone-else@example.test>");
            }
        }
    }
    assert_complete(&twin);
}

const PICK_CONFLICT_CHILD: &str = "GITVANE_PICK_CONFLICT_TWIN_CASE";
const PICK_CONFLICT_TEST: &str =
    "merge_operations_twin::cherry_pick_conflict_both_ways_match_stock_git";
const PICK_CONFLICT_CASES: &[&str] = &[
    "continue-us-git",
    "continue-git-us",
    "abort-us-git",
    "abort-git-us",
    "skip-us-git",
    "skip-git-us",
];

fn pick_conflict_fixture(path: &Path) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    commit_file(path, "file", "main\n", "main change");
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "file", "topic\n", "topic change");
    real_git(path, &["checkout", "-q", "main"]);
}

#[test]
fn cherry_pick_conflict_both_ways_match_stock_git() {
    let Ok(case) = std::env::var(PICK_CONFLICT_CHILD) else {
        assert_all_cases_succeed(PICK_CONFLICT_CHILD, PICK_CONFLICT_CASES, PICK_CONFLICT_TEST);
        return;
    };
    assert!(PICK_CONFLICT_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("pick-conflict-{case}"));
    pick_conflict_fixture(&twin.gitvane_path);
    pick_conflict_fixture(&twin.git_path);
    let topic = real_git(&twin.git_path, &["rev-parse", "topic"]);
    let start_gitvane = !case.ends_with("git-us");
    assert!(!real_git_output(&twin.git_path, &["cherry-pick", &topic]).status.success());
    if start_gitvane {
        let path = twin.gitvane_path.to_str().expect("utf8 path");
        let result = cherry_pick_commits(
            path,
            std::slice::from_ref(&topic),
            GitEnvironmentPolicy::HonourCaller,
        );
        assert!(result.is_ok(), "a conflicted pick returns an outcome, not an error: {result:?}");
        assert!(result.expect("outcome").conflict.is_some());
    } else {
        assert!(!real_git_output(&twin.gitvane_path, &["cherry-pick", &topic]).status.success());
    }
    assert_complete(&twin);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    if case.contains("continue") {
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join("file"), "resolved\n").expect("resolve conflict");
            real_git(path, &["add", "file"]);
        }
        real_git(&twin.git_path, &["cherry-pick", "--continue"]);
        // NGG-4248 D18: every direction finishes through GitVane.
        continue_cherry_pick(path, GitEnvironmentPolicy::HonourCaller).expect("continue pick");
    } else if case.contains("skip") {
        real_git(&twin.git_path, &["cherry-pick", "--skip"]);
        skip_cherry_pick(path, GitEnvironmentPolicy::HonourCaller).expect("skip pick");
    } else {
        real_git(&twin.git_path, &["cherry-pick", "--abort"]);
        abort_cherry_pick(path, GitEnvironmentPolicy::HonourCaller).expect("abort pick");
    }
    assert_complete(&twin);
}

const PICK_GIT_SEQUENCE_CHILD: &str = "GITVANE_PICK_GIT_SEQUENCE_TWIN_CASE";
const PICK_GIT_SEQUENCE_TEST: &str =
    "merge_operations_twin::cherry_pick_git_started_sequence_matches_stock_git";
const PICK_GIT_SEQUENCE_CASES: &[&str] = &["continue", "abort"];

fn pick_git_sequence_fixture(path: &Path) {
    prepare_repository(path);
    commit_file(path, "base", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "a", "a\n", "a");
    commit_file(path, "file", "topic\n", "b touches file");
    commit_file(path, "c", "c\n", "c");
    real_git(path, &["checkout", "-q", "main"]);
    commit_file(path, "file", "main\n", "main change");
}

// NGG-4248 review D2, D3: GitVane reads a git-started sequence's own state.
#[test]
fn cherry_pick_git_started_sequence_matches_stock_git() {
    let Ok(case) = std::env::var(PICK_GIT_SEQUENCE_CHILD) else {
        assert_all_cases_succeed(
            PICK_GIT_SEQUENCE_CHILD,
            PICK_GIT_SEQUENCE_CASES,
            PICK_GIT_SEQUENCE_TEST,
        );
        return;
    };
    assert!(PICK_GIT_SEQUENCE_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("pick-git-sequence-{case}"));
    pick_git_sequence_fixture(&twin.gitvane_path);
    pick_git_sequence_fixture(&twin.git_path);
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let topic_commits: Vec<String> =
        real_git(&twin.git_path, &["rev-list", "--reverse", "main..topic"])
            .lines()
            .map(str::to_owned)
            .collect();
    assert_eq!(topic_commits.len(), 3, "fixture must give three topic commits");
    for path in [&twin.gitvane_path, &twin.git_path] {
        let mut args = vec!["cherry-pick".to_owned()];
        args.extend(topic_commits.iter().cloned());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        assert!(!real_git_output(path, &arg_refs).status.success());
    }
    assert_complete(&twin);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    if case == "continue" {
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join("file"), "resolved\n").expect("resolve conflict");
            real_git(path, &["add", "file"]);
        }
        real_git(&twin.git_path, &["cherry-pick", "--continue"]);
        continue_cherry_pick(path, GitEnvironmentPolicy::HonourCaller)
            .expect("continue a git-started multi-pick sequence");
    } else {
        real_git(&twin.git_path, &["cherry-pick", "--abort"]);
        abort_cherry_pick(path, GitEnvironmentPolicy::HonourCaller)
            .expect("abort a git-started multi-pick sequence");
        assert_eq!(before, real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]));
    }
    assert_complete(&twin);
}

const REVERT_CHILD: &str = "GITVANE_REVERT_TWIN_CASE";
const REVERT_TEST: &str = "merge_operations_twin::revert_lifecycle_matches_stock_git";
const REVERT_CASES: &[&str] = &["one", "merge-with-mainline", "encoding", "encoding-unset"];

fn revert_fixture(path: &Path, case: &str) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    if case == "merge-with-mainline" {
        real_git(path, &["branch", "side"]);
        real_git(path, &["checkout", "-q", "side"]);
        commit_file(path, "side", "side\n", "side change");
        real_git(path, &["checkout", "-q", "main"]);
        real_git(path, &["merge", "--no-ff", "-m", "Merge branch 'side'", "side"]);
    } else if case == "encoding" {
        real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
        commit_file(path, "file", "one\n", "caf\u{e9} one");
    } else if case == "encoding-unset" {
        real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
        commit_file(path, "file", "one\n", "caf\u{e9} one");
        real_git(path, &["config", "--unset", "i18n.commitEncoding"]);
    } else {
        commit_file(path, "file", "one\n", "one");
    }
}

#[test]
fn revert_lifecycle_matches_stock_git() {
    let Ok(case) = std::env::var(REVERT_CHILD) else {
        assert_all_cases_succeed(REVERT_CHILD, REVERT_CASES, REVERT_TEST);
        return;
    };
    assert!(REVERT_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("revert-{case}"));
    revert_fixture(&twin.gitvane_path, &case);
    revert_fixture(&twin.git_path, &case);
    let target = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let before = target.clone();
    let mainline = if case == "merge-with-mainline" { Some(1) } else { None };
    let mut control_args = vec!["revert".to_owned(), "--no-edit".to_owned()];
    if let Some(index) = mainline {
        control_args.push("-m".to_owned());
        control_args.push(index.to_string());
    }
    control_args.push(target.clone());
    let control = real_git_output(
        &twin.git_path,
        &control_args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    let request = RevertRequest { commit_oid: target.clone(), mainline_parent_index: mainline };
    let result = revert_commit(path, &request, GitEnvironmentPolicy::HonourCaller);
    assert_eq!(result.is_ok(), control.status.success(), "{case}: {result:?}");
    let outcome = result.expect("revert succeeds");
    assert_ne!(before, outcome.commit_oid);
    assert_eq!(outcome.commit_oid, real_git(&twin.git_path, &["rev-parse", "HEAD"]));
    assert_complete(&twin);
}

const REVERT_CONFLICT_CHILD: &str = "GITVANE_REVERT_CONFLICT_TWIN_CASE";
const REVERT_CONFLICT_TEST: &str =
    "merge_operations_twin::revert_conflict_both_ways_match_stock_git";
const REVERT_CONFLICT_CASES: &[&str] =
    &["continue-us-git", "continue-git-us", "abort-us-git", "abort-git-us"];

fn revert_conflict_fixture(path: &Path) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    commit_file(path, "file", "changed\n", "changed");
    commit_file(path, "file", "changed again\n", "changed again");
}

#[test]
fn revert_conflict_both_ways_match_stock_git() {
    let Ok(case) = std::env::var(REVERT_CONFLICT_CHILD) else {
        assert_all_cases_succeed(
            REVERT_CONFLICT_CHILD,
            REVERT_CONFLICT_CASES,
            REVERT_CONFLICT_TEST,
        );
        return;
    };
    assert!(REVERT_CONFLICT_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("revert-conflict-{case}"));
    revert_conflict_fixture(&twin.gitvane_path);
    revert_conflict_fixture(&twin.git_path);
    let target = real_git(&twin.git_path, &["rev-parse", "HEAD~1"]);
    let start_gitvane = !case.ends_with("git-us");
    assert!(!real_git_output(&twin.git_path, &["revert", "--no-edit", &target]).status.success());
    if start_gitvane {
        let path = twin.gitvane_path.to_str().expect("utf8 path");
        let request = RevertRequest { commit_oid: target.clone(), mainline_parent_index: None };
        let result = revert_commit(path, &request, GitEnvironmentPolicy::HonourCaller);
        assert!(result.is_err(), "a conflicted revert must be reported as unresolved");
    } else {
        assert!(
            !real_git_output(&twin.gitvane_path, &["revert", "--no-edit", &target])
                .status
                .success()
        );
    }
    assert_complete(&twin);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    if case.contains("continue") {
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join("file"), "resolved\n").expect("resolve conflict");
            real_git(path, &["add", "file"]);
        }
        real_git(&twin.git_path, &["revert", "--continue"]);
        // NGG-4248 D18: every direction finishes through GitVane.
        continue_revert(path, GitEnvironmentPolicy::HonourCaller).expect("continue revert");
    } else {
        real_git(&twin.git_path, &["revert", "--abort"]);
        abort_revert(path, GitEnvironmentPolicy::HonourCaller).expect("abort revert");
    }
    assert_complete(&twin);
}

#[test]
fn local_pull_request_merge_matches_stock_git() {
    for strategy in [LocalMergeStrategy::Merge, LocalMergeStrategy::Squash] {
        let name = match strategy {
            LocalMergeStrategy::Merge => "local-pr-merge",
            LocalMergeStrategy::Squash => "local-pr-squash",
        };
        let twin = TwinRepos::init(name);
        for path in [&twin.gitvane_path, &twin.git_path] {
            prepare_repository(path);
            commit_file(path, "file", "base\n", "base");
            real_git(path, &["branch", "feature"]);
            real_git(path, &["checkout", "-q", "feature"]);
            commit_file(path, "file", "feature\n", "feature change");
            real_git(path, &["checkout", "-q", "main"]);
        }
        let base = real_git(&twin.git_path, &["rev-parse", "main"]);
        let head = real_git(&twin.git_path, &["rev-parse", "feature"]);
        let message = "Merge local pull request NGG-LP-1: feature";
        let control_args: Vec<&str> = match strategy {
            LocalMergeStrategy::Merge => vec!["merge", "--no-ff", "-m", message, "feature"],
            LocalMergeStrategy::Squash => vec!["merge", "--squash", "feature"],
        };
        let control = real_git_output(&twin.git_path, &control_args);
        assert!(control.status.success(), "{}", String::from_utf8_lossy(&control.stderr));
        if strategy == LocalMergeStrategy::Squash {
            let commit =
                real_git_output(&twin.git_path, &["commit", "--allow-empty", "-m", message]);
            assert!(commit.status.success());
        }
        let path = twin.gitvane_path.to_str().expect("utf8 path");
        let id = LocalPullRequestId::parse("ngg-lp-1").expect("valid id");
        create_local_pull_request(
            path,
            &CreateLocalPullRequestRequest {
                id: id.clone(),
                title: "feature".to_owned(),
                base: base.clone(),
                head: head.clone(),
            },
            GitEnvironmentPolicy::HonourCaller,
        )
        .expect("create local pull request");
        let request = MergeLocalPullRequestRequest {
            id,
            strategy,
            expected_head_oid: head.clone(),
            expected_base_oid: base.clone(),
            target_branch: "refs/heads/main".to_owned(),
            squash_message: match strategy {
                LocalMergeStrategy::Squash => Some(message.to_owned()),
                LocalMergeStrategy::Merge => None,
            },
        };
        let gate = LocalMergeGate { checks: LocalCheckVerdict::Green };
        let outcome = merge_local_pull_request_with_rendezvous(
            path,
            &request,
            &gate,
            GitEnvironmentPolicy::HonourCaller,
            || Ok(0),
            StructuralPolicy::Disabled,
        )
        .expect("local pull request merge");
        let merge_oid = match outcome {
            MergeLocalPullRequestOutcome::Merged { merge_oid, .. } => merge_oid,
            other => panic!("expected a merged outcome, got {other:?}"),
        };
        let gitvane_commit = twin
            .gitvane
            .find_commit(git2::Oid::from_str(&merge_oid).expect("parse merge oid"))
            .expect("gitvane merge commit");
        let git_commit = twin
            .git
            .find_commit(
                git2::Oid::from_str(&real_git(&twin.git_path, &["rev-parse", "HEAD"]))
                    .expect("parse control oid"),
            )
            .expect("git merge commit");
        assert_eq!(gitvane_commit.tree_id(), git_commit.tree_id(), "{name}: tree diverged");
        assert_eq!(
            gitvane_commit.parent_ids().collect::<Vec<_>>(),
            git_commit.parent_ids().collect::<Vec<_>>(),
            "{name}: parents diverged"
        );
    }
}

const PICK_OPTIONS_CHILD: &str = "GITVANE_PICK_OPTIONS_TWIN_CASE";
const PICK_OPTIONS_TEST: &str =
    "merge_operations_twin::cherry_pick_sequence_options_match_stock_git";
const PICK_OPTIONS_CASES: &[&str] =
    &["record-origin", "signoff", "no-commit", "strategy-theirs", "allow-empty", "mainline"];

fn pick_options_fixture(path: &Path, delete_conflict: bool) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "a", "a\n", "a");
    if delete_conflict {
        real_git(path, &["rm", "-q", "file"]);
        real_git(path, &["commit", "-qm", "b deletes file"]);
    } else {
        commit_file(path, "file", "topic\n", "b touches file");
    }
    commit_file(path, "c", "c\n", "c");
    real_git(path, &["checkout", "-q", "main"]);
    commit_file(path, "file", "main\n", "main change");
}

fn revert_mainline_fixture(path: &Path) {
    prepare_repository(path);
    fs::write(path.join("file"), "l1\nl2\nl3\n").expect("write fixture file");
    real_git(path, &["add", "file"]);
    real_git(path, &["commit", "-qm", "base"]);
    fs::write(path.join("file"), "l1\nTWO\nl3\n").expect("write fixture file");
    real_git(path, &["commit", "-qam", "B_two"]);
    real_git(path, &["branch", "side"]);
    real_git(path, &["checkout", "-q", "side"]);
    commit_file(path, "file2", "side\n", "side1");
    real_git(path, &["checkout", "-q", "main"]);
    real_git(path, &["merge", "--no-ff", "-m", "Merge branch 'side'", "side"]);
    fs::write(path.join("file"), "l1\nTHREE\nl3\n").expect("write fixture file");
    real_git(path, &["commit", "-qam", "D_three"]);
}

// NGG-4248 review D5: GitVane must honour a git-started sequence's opts.
#[test]
fn cherry_pick_sequence_options_match_stock_git() {
    let Ok(case) = std::env::var(PICK_OPTIONS_CHILD) else {
        assert_all_cases_succeed(PICK_OPTIONS_CHILD, PICK_OPTIONS_CASES, PICK_OPTIONS_TEST);
        return;
    };
    assert!(PICK_OPTIONS_CASES.contains(&case.as_str()));
    if case == "mainline" {
        let twin = TwinRepos::init("pick-options-mainline");
        revert_mainline_fixture(&twin.gitvane_path);
        revert_mainline_fixture(&twin.git_path);
        let b = real_git(&twin.git_path, &["log", "--format=%H", "--grep=B_two"]);
        let merge = real_git(&twin.git_path, &["log", "--merges", "--format=%H", "-1"]);
        for path in [&twin.gitvane_path, &twin.git_path] {
            assert!(
                !real_git_output(path, &["revert", "-m", "1", "--no-edit", &b, &merge])
                    .status
                    .success()
            );
        }
        assert_complete(&twin);
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join("file"), "resolved\n").expect("resolve conflict");
            real_git(path, &["add", "file"]);
        }
        real_git(&twin.git_path, &["revert", "--continue"]);
        let path = twin.gitvane_path.to_str().expect("utf8 path");
        continue_revert(path, GitEnvironmentPolicy::HonourCaller)
            .expect("continue a git-started revert honouring sequencer/opts mainline");
        assert_complete(&twin);
        return;
    }
    let twin = TwinRepos::init(&format!("pick-options-{case}"));
    let delete_conflict = case == "strategy-theirs";
    pick_options_fixture(&twin.gitvane_path, delete_conflict);
    pick_options_fixture(&twin.git_path, delete_conflict);
    let topic_commits: Vec<String> =
        real_git(&twin.git_path, &["rev-list", "--reverse", "main..topic"])
            .lines()
            .map(str::to_owned)
            .collect();
    assert_eq!(topic_commits.len(), 3, "fixture must give three topic commits");
    let mut pick_args = vec!["cherry-pick".to_owned()];
    match case.as_str() {
        "record-origin" => pick_args.push("-x".to_owned()),
        "signoff" => pick_args.push("-s".to_owned()),
        "no-commit" => pick_args.push("-n".to_owned()),
        "strategy-theirs" => pick_args.extend([
            "--strategy".to_owned(),
            "ort".to_owned(),
            "-X".to_owned(),
            "theirs".to_owned(),
        ]),
        "allow-empty" => pick_args.push("--allow-empty".to_owned()),
        _ => unreachable!("case already validated against PICK_OPTIONS_CASES"),
    }
    pick_args.extend(topic_commits.iter().cloned());
    for path in [&twin.gitvane_path, &twin.git_path] {
        let arg_refs: Vec<&str> = pick_args.iter().map(String::as_str).collect();
        assert!(!real_git_output(path, &arg_refs).status.success());
    }
    assert_complete(&twin);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    for conflict_path in [&twin.gitvane_path, &twin.git_path] {
        fs::write(conflict_path.join("file"), "resolved\n").expect("resolve conflict");
        real_git(conflict_path, &["add", "file"]);
    }
    if case == "no-commit" {
        // NGG-4248: git also refuses -n's second conflict; only the
        // refusal is checked here, not the exact state.
        let control = real_git_output(&twin.git_path, &["cherry-pick", "--continue"]);
        assert!(!control.status.success(), "{case}: git must also refuse");
        let result = continue_cherry_pick(path, GitEnvironmentPolicy::HonourCaller);
        assert!(result.is_err(), "{case}: gitvane must refuse like git: {result:?}");
        return;
    }
    real_git(&twin.git_path, &["cherry-pick", "--continue"]);
    continue_cherry_pick(path, GitEnvironmentPolicy::HonourCaller)
        .expect("continue a git-started pick honouring sequencer/opts");
    assert_complete(&twin);
}

fn commit_file_empty_message(path: &Path, name: &str, content: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "--allow-empty-message", "-qm", ""]);
}

fn pick_allow_empty_message_fixture(path: &Path) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    commit_file_empty_message(path, "a", "a\n");
    commit_file(path, "file", "topic\n", "b touches file");
    commit_file_empty_message(path, "c", "c\n");
    real_git(path, &["checkout", "-q", "main"]);
    commit_file(path, "file", "main\n", "main change");
}

// NGG-4248: real git only honours allow-empty-message for a clean step;
// --continue's own resolution commit refuses an empty message either
// way (proven in exp-fixD2/emptymsg8..16), so only the resumed clean
// step after --continue is exercised here.
#[test]
fn cherry_pick_allow_empty_message_matches_stock_git() {
    if isolated_child() {
        return;
    }
    let twin = TwinRepos::init("pick-allow-empty-message");
    pick_allow_empty_message_fixture(&twin.gitvane_path);
    pick_allow_empty_message_fixture(&twin.git_path);
    let topic_commits: Vec<String> =
        real_git(&twin.git_path, &["rev-list", "--reverse", "main..topic"])
            .lines()
            .map(str::to_owned)
            .collect();
    assert_eq!(topic_commits.len(), 3, "fixture must give three topic commits");
    for path in [&twin.gitvane_path, &twin.git_path] {
        let mut args = vec!["cherry-pick".to_owned(), "--allow-empty-message".to_owned()];
        args.extend(topic_commits.iter().cloned());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        assert!(!real_git_output(path, &arg_refs).status.success());
    }
    assert_complete(&twin);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    for conflict_path in [&twin.gitvane_path, &twin.git_path] {
        fs::write(conflict_path.join("file"), "resolved\n").expect("resolve conflict");
        real_git(conflict_path, &["add", "file"]);
    }
    real_git(&twin.git_path, &["cherry-pick", "--continue"]);
    continue_cherry_pick(path, GitEnvironmentPolicy::HonourCaller)
        .expect("continue, then apply the resumed empty-message step like git");
    assert_complete(&twin);
}

const REVERT_GIT_SEQUENCE_CHILD: &str = "GITVANE_REVERT_GIT_SEQUENCE_TWIN_CASE";
const REVERT_GIT_SEQUENCE_TEST: &str =
    "merge_operations_twin::revert_git_started_sequence_matches_stock_git";
const REVERT_GIT_SEQUENCE_CASES: &[&str] = &["continue", "abort"];

fn revert_git_sequence_fixture(path: &Path) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    commit_file(path, "a", "a\n", "add a");
    commit_file(path, "file", "mid\n", "change file");
    commit_file(path, "c", "c\n", "add c");
    commit_file(path, "file", "after\n", "change file again");
}

// NGG-4248 review D2 High 1: one continuation loop, shared with cherry-pick.
#[test]
fn revert_git_started_sequence_matches_stock_git() {
    let Ok(case) = std::env::var(REVERT_GIT_SEQUENCE_CHILD) else {
        assert_all_cases_succeed(
            REVERT_GIT_SEQUENCE_CHILD,
            REVERT_GIT_SEQUENCE_CASES,
            REVERT_GIT_SEQUENCE_TEST,
        );
        return;
    };
    assert!(REVERT_GIT_SEQUENCE_CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("revert-git-sequence-{case}"));
    revert_git_sequence_fixture(&twin.gitvane_path);
    revert_git_sequence_fixture(&twin.git_path);
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let targets: Vec<String> =
        real_git(&twin.git_path, &["rev-list", "--reverse", "HEAD~4..HEAD~1"])
            .lines()
            .map(str::to_owned)
            .collect();
    assert_eq!(targets.len(), 3, "fixture must give three revert targets");
    for path in [&twin.gitvane_path, &twin.git_path] {
        let mut args = vec!["revert".to_owned(), "--no-edit".to_owned()];
        args.extend(targets.iter().cloned());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        assert!(!real_git_output(path, &arg_refs).status.success());
    }
    assert_complete(&twin);
    let path = twin.gitvane_path.to_str().expect("utf8 path");
    if case == "continue" {
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join("file"), "resolved\n").expect("resolve conflict");
            real_git(path, &["add", "file"]);
        }
        real_git(&twin.git_path, &["revert", "--continue"]);
        continue_revert(path, GitEnvironmentPolicy::HonourCaller)
            .expect("continue a git-started multi-revert sequence");
    } else {
        real_git(&twin.git_path, &["revert", "--abort"]);
        abort_revert(path, GitEnvironmentPolicy::HonourCaller)
            .expect("abort a git-started multi-revert sequence");
        assert_eq!(before, real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]));
    }
    assert_complete(&twin);
}
