#![cfg(unix)]

use std::fs;
use std::path::Path;

use git_engine::{GitEnvironmentPolicy, StructuralPolicy, continue_native_rebase};

use crate::common::git_twin::{
    TwinRepos, assert_identical, real_git, real_git_output, spawn_gitvane_child,
};
use crate::common::git_version::{Version, case_runs_on_this_git};

fn assert_all_cases_succeed(
    marker_env: &str,
    cases: &[&str],
    exact_test_path: &str,
    required_versions: &[(&str, Version)],
    minimum_compared: usize,
) {
    let compared: Vec<&str> = cases
        .iter()
        .copied()
        .filter(|case| case_runs_on_this_git(case, required_versions))
        .collect();
    assert!(
        compared.len() >= minimum_compared,
        "only {} of {} cases ran against this git, need at least {minimum_compared}",
        compared.len(),
        cases.len()
    );
    let failures: Vec<String> = compared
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
        compared.len(),
        failures.join("\n---\n")
    );
}

const CHILD: &str = "GITVANE_STRATEGY_OPTIONS_TWIN_CASE";
const TEST: &str = "merge_strategy_options::strategy_options_match_stock_git";
const CASES: &[&str] = &[
    "ours",
    "theirs",
    "ignore-space-change",
    "ignore-all-space",
    "ignore-space-at-eol",
    "ignore-cr-at-eol",
    "renormalize",
    "find-renames=25",
    "no-renames",
    "diff-algorithm=myers",
    "subtree=vendor/lib",
    "subtree=pkg/lib",
];

const RESOLVED_TRIGGER: &[u8] = b"resolved-trigger\n";
const RESOLVED_SUBJECT: &[u8] = b"resolved-subject\n";

fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
    real_git(path, &["config", "core.editor", "true"]);
}

fn write(path: &Path, name: &str, content: &[u8]) {
    fs::write(path.join(name), content).expect("write fixture file");
}

fn add_commit(path: &Path, message: &str) {
    real_git(path, &["add", "."]);
    real_git(path, &["commit", "-qm", message]);
}

struct SubjectContent {
    base: &'static [u8],
    upstream: &'static [u8],
    topic: &'static [u8],
}

fn uniform_fixture(path: &Path, content: &SubjectContent) {
    write(path, "trigger.txt", b"trigger-base\n");
    write(path, "subject.txt", content.base);
    add_commit(path, "base");
    real_git(path, &["branch", "upstream"]);
    real_git(path, &["checkout", "-q", "upstream"]);
    real_git(path, &["rm", "-q", "trigger.txt"]);
    write(path, "subject.txt", content.upstream);
    add_commit(path, "upstream");
    real_git(path, &["checkout", "-q", "main"]);
    write(path, "trigger.txt", b"trigger-topic\n");
    add_commit(path, "topic trigger");
    write(path, "subject.txt", content.topic);
    add_commit(path, "topic subject");
}

fn renormalize_fixture(path: &Path) {
    write(path, "trigger.txt", b"trigger-base\n");
    write(path, "subject.txt", b"value\r\n");
    add_commit(path, "base");
    real_git(path, &["branch", "upstream"]);
    real_git(path, &["checkout", "-q", "upstream"]);
    real_git(path, &["rm", "-q", "trigger.txt"]);
    write(path, ".gitattributes", b"subject.txt text eol=lf\n");
    write(path, "subject.txt", b"value\n");
    add_commit(path, "upstream");
    real_git(path, &["checkout", "-q", "main"]);
    write(path, "trigger.txt", b"trigger-topic\n");
    add_commit(path, "topic trigger");
    write(path, "subject.txt", b"value-topic\r\n");
    add_commit(path, "topic subject");
}

fn rename_fixture(path: &Path) {
    write(path, "trigger.txt", b"trigger-base\n");
    write(path, "old-name.txt", b"line one\nline two\nline three\nline four\nline five\n");
    add_commit(path, "base");
    real_git(path, &["branch", "upstream"]);
    real_git(path, &["checkout", "-q", "upstream"]);
    real_git(path, &["rm", "-q", "trigger.txt"]);
    real_git(path, &["mv", "old-name.txt", "renamed.txt"]);
    add_commit(path, "upstream renames");
    real_git(path, &["checkout", "-q", "main"]);
    write(path, "trigger.txt", b"trigger-topic\n");
    add_commit(path, "topic trigger");
    write(path, "old-name.txt", b"line one\nline two\nline three\nedited\nline five\n");
    add_commit(path, "topic edits old-name");
}

fn subtree_fixture(path: &Path) {
    write(path, "trigger.txt", b"trigger-base\n");
    add_commit(path, "base");
    real_git(path, &["branch", "upstream"]);
    real_git(path, &["checkout", "-q", "upstream"]);
    real_git(path, &["rm", "-q", "trigger.txt"]);
    fs::create_dir_all(path.join("vendor/lib")).expect("create nested fixture directory");
    write(path, "vendor/lib/subject.txt", b"upstream-value\n");
    add_commit(path, "upstream");
    real_git(path, &["checkout", "-q", "main"]);
    write(path, "trigger.txt", b"trigger-topic\n");
    add_commit(path, "topic trigger");
    write(path, "subject.txt", b"topic-value\n");
    add_commit(path, "topic subject");
}

fn moved_subtree_fixture(path: &Path) {
    for folder in ["a", "b"] {
        fs::create_dir_all(path.join(folder)).expect("create fixture directory");
    }
    write(path, "trigger.txt", b"trigger-base\n");
    write(path, "a/moved.txt", b"line one\nline two\nline three\nline four\nline five\n");
    write(path, "b/kept.txt", b"kept\n");
    add_commit(path, "base");
    real_git(path, &["branch", "upstream"]);
    real_git(path, &["checkout", "-q", "upstream"]);
    fs::create_dir_all(path.join("pkg/lib")).expect("create subtree directory");
    real_git(path, &["rm", "-q", "trigger.txt"]);
    real_git(path, &["mv", "a", "b", "pkg/lib/"]);
    real_git(path, &["mv", "pkg/lib/a/moved.txt", "pkg/lib/b/moved.txt"]);
    add_commit(path, "upstream moves everything");
    real_git(path, &["checkout", "-q", "main"]);
    write(path, "trigger.txt", b"trigger-topic\n");
    add_commit(path, "topic trigger");
    write(path, "b/kept.txt", b"kept\nedited\n");
    add_commit(path, "topic edits kept");
}

fn build_case(path: &Path, case: &str) {
    prepare_repository(path);
    match case {
        "renormalize" => renormalize_fixture(path),
        "no-renames" => rename_fixture(path),
        case if case.starts_with("find-renames") => rename_fixture(path),
        "subtree=pkg/lib" => moved_subtree_fixture(path),
        case if case.starts_with("subtree") => subtree_fixture(path),
        case if case.starts_with("diff-algorithm") => uniform_fixture(
            path,
            &SubjectContent {
                base: b"a\nb\nc\nd\ne\n",
                upstream: b"a\nB\nc\nd\ne\n",
                topic: b"a\nb\nc\nD\ne\n",
            },
        ),
        "ours" | "theirs" => uniform_fixture(
            path,
            &SubjectContent {
                base: b"shared\n",
                upstream: b"upstream-value\n",
                topic: b"topic-value\n",
            },
        ),
        "ignore-space-change" => uniform_fixture(
            path,
            &SubjectContent { base: b"a  b\n", upstream: b"a    b\n", topic: b"a  b extra\n" },
        ),
        "ignore-all-space" => uniform_fixture(
            path,
            &SubjectContent { base: b"a b\n", upstream: b"ab\n", topic: b"a b extra\n" },
        ),
        "ignore-space-at-eol" => uniform_fixture(
            path,
            &SubjectContent { base: b"value   \n", upstream: b"value\n", topic: b"value!!!\n" },
        ),
        "ignore-cr-at-eol" => uniform_fixture(
            path,
            &SubjectContent { base: b"value\r\n", upstream: b"value\n", topic: b"VALUE\r\n" },
        ),
        _ => unreachable!("{case}: unhandled strategy option case"),
    }
}

fn resolve(path: &Path, file: &str, content: &[u8]) {
    fs::write(path.join(file), content).expect("write conflict resolution");
    real_git(path, &["add", "--", file]);
}

// A strategy option (no-renames, subtree=...) changes which path is really
// conflicted (old-name.txt instead of subject.txt, or shifted under the
// subtree prefix): ask git which paths are unmerged instead of guessing
// one name per fixture (NGG-4248).
fn resolve_conflicts(path: &Path, content: &[u8]) {
    let output = real_git_output(path, &["diff", "--name-only", "--diff-filter=U"]);
    assert!(output.status.success(), "list unmerged paths");
    for file in String::from_utf8_lossy(&output.stdout).lines() {
        resolve(path, file, content);
    }
}

#[test]
fn strategy_options_match_stock_git() {
    let Ok(case) = std::env::var(CHILD) else {
        assert_all_cases_succeed(CHILD, CASES, TEST, &[("no-renames", (2, 54, 0))], 11);
        return;
    };
    assert!(CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("strategy-opt-{}", case.replace(['=', '/'], "-")));
    for path in [&twin.gitvane_path, &twin.git_path] {
        build_case(path, &case);
    }
    for path in [&twin.gitvane_path, &twin.git_path] {
        let started =
            real_git_output(path, &["rebase", "--merge", "-X", case.as_str(), "upstream"]);
        assert!(!started.status.success(), "{case}: trigger.txt must force a pause");
    }
    assert!(
        twin.gitvane.path().join("rebase-merge").is_dir(),
        "{case}: gitvane rebase-merge state"
    );
    assert!(twin.git.path().join("rebase-merge").is_dir(), "{case}: git rebase-merge state");
    for path in [&twin.gitvane_path, &twin.git_path] {
        resolve_conflicts(path, RESOLVED_TRIGGER);
    }
    let control_first = real_git_output(&twin.git_path, &["rebase", "--continue"]);
    let gitvane_path = twin.gitvane_path.to_str().expect("gitvane path utf8");
    if control_first.status.success() {
        continue_native_rebase(
            gitvane_path,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .expect("gitvane continue resolves cleanly");
    } else {
        let gitvane_first = continue_native_rebase(
            gitvane_path,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        );
        assert!(gitvane_first.is_err(), "{case}: gitvane must also re-pause");
        for path in [&twin.gitvane_path, &twin.git_path] {
            resolve_conflicts(path, RESOLVED_SUBJECT);
        }
        let control_second = real_git_output(&twin.git_path, &["rebase", "--continue"]);
        assert!(
            control_second.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&control_second.stderr)
        );
        continue_native_rebase(
            gitvane_path,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .expect("gitvane second continue resolves cleanly");
    }
    assert_identical(&twin);
}
