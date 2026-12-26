use std::{fs, path::Path};

use git_engine::{
    GitEnvironmentPolicy, StructuralPolicy, abort_native_rebase, continue_native_rebase,
    run_native_rebase, run_native_rebase_alone, run_native_rebase_onto, skip_native_rebase,
};
use git2::Repository;

use crate::common::git_twin::{
    TwinRepos, assert_head_matches, assert_index_matches, assert_refs_match,
    assert_worktree_matches, real_git, real_git_output, spawn_gitvane_child,
};
use crate::common::git_version::{Version, case_runs_on_this_git, running_git_version};

const MERGE_STEPS_NAMED_AS_NOW: Version = (2, 50, 1);
const LARGE_TODO_COMMITS: usize = 40;
const LARGE_TODO_SUBJECT_BYTES: usize = 30_000;

pub(super) fn assert_all_cases_succeeded(
    marker_env: &str,
    exact_test_path: &str,
    labels: &[String],
    required_versions: &[(&str, Version)],
    minimum_compared: usize,
) {
    let compared: Vec<&String> =
        labels.iter().filter(|label| case_runs_on_this_git(label, required_versions)).collect();
    assert!(
        compared.len() >= minimum_compared,
        "only {} of {} cases ran against this git, need at least {minimum_compared}",
        compared.len(),
        labels.len()
    );
    let failures: Vec<String> = compared
        .iter()
        .filter_map(|label| {
            let output = spawn_gitvane_child(marker_env, label, exact_test_path);
            (!output.status.success()).then(|| {
                format!(
                    "case {label}:\nstdout:\n{}\nstderr:\n{}",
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

const CHILD: &str = "GITVANE_REBASE_TWIN_CASE";
const TEST: &str = "rebase_twin::rebase_matches_stock_git";
const CASES: &[&str] = &[
    "linear",
    "onto",
    "up-to-date",
    "patch-upstream",
    "empty",
    "merge",
    "continue-us-git",
    "continue-git-us",
    "skip-us-git",
    "skip-git-us",
    "abort-us-git",
    "abort-git-us",
    "apply-continue",
    "apply-skip",
    "apply-abort",
    "autostash-clean",
    "autostash-conflict",
    "merge-config",
    "update-refs",
    "alone",
    "encoding",
    "encoding-unset",
    "autostash-staged",
    "autostash-sparse",
    "empty-message",
    "large-todo",
];

pub(super) fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
    real_git(path, &["config", "core.editor", "true"]);
}

pub(super) fn assert_results_match(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_head_matches(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
}

// Older git calls a replayed merge "(pick)" in the reflog and counts other
// lines in rebase-merge/end; the commits are the same. See NGG-4248.
pub(super) fn assert_replayed_merges_match(twin: &TwinRepos) {
    if running_git_version() < MERGE_STEPS_NAMED_AS_NOW {
        eprintln!("comparing the results only: this git names merge steps differently");
        assert_results_match(twin);
    } else {
        assert_complete_snapshot(twin);
    }
}

pub(super) fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).unwrap();
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

fn fixture(path: &Path, case: &str) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "upstream"]);
    if case == "empty" {
        real_git(path, &["commit", "--allow-empty", "-qm", "empty"]);
    } else if case == "autostash-conflict" {
        commit_file(path, "topic", "topic\n", "topic");
    } else if case == "encoding" {
        real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
        commit_file(path, "file", "topic\n", "caf\u{e9} au lait");
    } else if case == "encoding-unset" {
        real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
        commit_file(path, "file", "topic\n", "caf\u{e9} au lait");
        real_git(path, &["config", "--unset", "i18n.commitEncoding"]);
    } else if case == "autostash-sparse" {
        commit_file(path, "file", "topic\n", "topic");
        commit_file(path, "sparse-file", "sparse content\n", "add sparse-file");
    } else if case == "empty-message" {
        fs::write(path.join("file"), "topic\n").expect("write topic file");
        real_git(path, &["add", "--", "file"]);
        real_git(path, &["commit", "-q", "--allow-empty-message", "-m", ""]);
    } else if case == "large-todo" {
        for number in 0..LARGE_TODO_COMMITS {
            commit_file(
                path,
                &format!("large-{number}"),
                "content\n",
                &"x".repeat(LARGE_TODO_SUBJECT_BYTES),
            );
        }
    } else {
        commit_file(path, "file", "topic\n", "topic");
    }
    if matches!(case, "merge" | "merge-config") {
        real_git(path, &["checkout", "-qb", "side", "HEAD~1"]);
        commit_file(path, "side", "side\n", "side");
        real_git(path, &["checkout", "-q", "main"]);
        real_git(path, &["merge", "--no-ff", "-qm", "merge side", "side"]);
        if case == "merge-config" {
            real_git(path, &["config", "rebase.rebaseMerges", "true"]);
        }
    }
    real_git(path, &["checkout", "-q", "upstream"]);
    if case.contains("continue")
        || case.contains("skip")
        || case.contains("abort")
        || case == "autostash-conflict"
    {
        commit_file(path, "file", "upstream\n", "upstream");
    } else if case == "patch-upstream" {
        commit_file(path, "file", "topic\n", "same patch upstream");
    } else if case != "up-to-date" {
        commit_file(path, "other", "upstream\n", "upstream");
    }
    real_git(path, &["checkout", "-q", "main"]);
    if case == "onto" {
        real_git(path, &["checkout", "-qb", "newbase", "upstream"]);
        commit_file(path, "newbase-only", "newbase\n", "newbase");
        real_git(path, &["checkout", "-q", "main"]);
    }
    if case.starts_with("autostash") {
        if case == "autostash-sparse" {
            real_git(path, &["update-index", "--skip-worktree", "sparse-file"]);
            fs::remove_file(path.join("sparse-file")).expect("remove sparse-file");
        } else {
            fs::write(path.join("file"), "local edits\n").expect("write local edits");
        }
        if case == "autostash-staged" {
            fs::write(path.join("staged-new"), "new staged content\n").expect("write staged-new");
            real_git(path, &["add", "--", "staged-new"]);
        }
        real_git(path, &["config", "rebase.autoStash", "true"]);
    }
    if matches!(case, "update-refs" | "alone") {
        real_git(path, &["branch", "other-topic", "main"]);
        real_git(path, &["config", "rebase.updateRefs", "true"]);
    }
    if case.starts_with("apply-") {
        real_git(path, &["config", "rebase.backend", "apply"]);
    }
}

#[test]
fn rebase_matches_stock_git() {
    let Ok(case) = std::env::var(CHILD) else {
        let labels: Vec<String> = CASES.iter().map(|case| case.to_string()).collect();
        assert_all_cases_succeeded(CHILD, TEST, &labels, &[("merge-config", (2, 41, 0))], 22);
        return;
    };
    assert!(CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("rebase-twin-{case}"));
    fixture(&twin.gitvane_path, &case);
    fixture(&twin.git_path, &case);
    let old = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let upstream = real_git(&twin.git_path, &["rev-parse", "upstream"]);
    let newbase = (case == "onto").then(|| real_git(&twin.git_path, &["rev-parse", "newbase"]));
    let start_gitvane = !case.ends_with("git-us") && !case.starts_with("apply-");
    let control = if case == "alone" {
        real_git_output(
            &twin.git_path,
            &["-c", "rebase.updateRefs=false", "rebase", upstream.as_str()],
        )
    } else if case == "onto" {
        let newbase = newbase.as_deref().expect("onto fixture creates newbase");
        real_git_output(&twin.git_path, &["rebase", "--onto", newbase, upstream.as_str()])
    } else {
        real_git_output(&twin.git_path, &["rebase", upstream.as_str()])
    };
    let in_conflict = case.contains("continue") || case.contains("skip") || case.contains("abort");
    if case != "up-to-date" {
        assert!(
            old != real_git(&twin.git_path, &["rev-parse", "HEAD"])
                || twin.git.path().join("rebase-merge").is_dir()
                || twin.git.path().join("rebase-apply").is_dir()
                || case == "autostash-conflict"
        );
    }
    if start_gitvane {
        let result = if case == "alone" {
            run_native_rebase_alone(
                twin.gitvane_path.to_str().unwrap(),
                &upstream,
                &old,
                GitEnvironmentPolicy::HonourCaller,
                StructuralPolicy::Disabled,
            )
        } else if case == "onto" {
            let newbase = newbase.as_deref().expect("onto fixture creates newbase");
            run_native_rebase_onto(
                twin.gitvane_path.to_str().unwrap(),
                &upstream,
                newbase,
                &old,
                GitEnvironmentPolicy::HonourCaller,
                StructuralPolicy::Disabled,
            )
        } else {
            run_native_rebase(
                twin.gitvane_path.to_str().unwrap(),
                &upstream,
                &old,
                GitEnvironmentPolicy::HonourCaller,
                StructuralPolicy::Disabled,
            )
        };
        if case == "autostash-conflict" {
            assert!(matches!(result, Err(shared_errors::Error::RebasedLocalChanges { .. })));
        } else {
            assert_eq!(result.is_ok(), control.status.success(), "{case}: {result:?}");
        }
    } else {
        let result = real_git_output(&twin.gitvane_path, &["rebase", upstream.as_str()]);
        assert_eq!(result.status.success(), control.status.success());
    }
    if in_conflict {
        assert!(!control.status.success());
        assert_complete_snapshot(&twin);
        if case.contains("continue") {
            for path in [&twin.gitvane_path, &twin.git_path] {
                fs::write(path.join("file"), "resolved\n").unwrap();
                real_git(path, &["add", "file"]);
            }
        }
        let flag = if case.contains("continue") {
            "--continue"
        } else if case.contains("skip") {
            "--skip"
        } else {
            "--abort"
        };
        real_git(&twin.git_path, &["rebase", flag]);
        if start_gitvane {
            real_git(&twin.gitvane_path, &["rebase", flag]);
        } else {
            let path = twin.gitvane_path.to_str().unwrap();
            match flag {
                "--continue" => {
                    continue_native_rebase(
                        path,
                        GitEnvironmentPolicy::HonourCaller,
                        StructuralPolicy::Disabled,
                    )
                    .unwrap();
                }
                "--skip" => {
                    skip_native_rebase(
                        path,
                        GitEnvironmentPolicy::HonourCaller,
                        StructuralPolicy::Disabled,
                    )
                    .unwrap();
                }
                _ => {
                    abort_native_rebase(path, GitEnvironmentPolicy::HonourCaller).unwrap();
                }
            }
        }
    }
    assert_complete_snapshot(&twin);
}

pub(super) use crate::common::git_twin::assert_identical as assert_complete_snapshot;

#[cfg(unix)]
#[test]
fn interactive_todos_started_by_git_continue_without_git() {
    const MARKER: &str = "GITVANE_INTERACTIVE_TWIN";
    const TEST_PATH: &str = "rebase_twin::interactive_todos_started_by_git_continue_without_git";
    const COMMANDS: &[&str] = &["edit", "reword", "squash", "fixup", "exec", "break", "labels"];
    let Ok(command) = std::env::var(MARKER) else {
        let labels: Vec<String> = COMMANDS.iter().map(|command| command.to_string()).collect();
        assert_all_cases_succeeded(MARKER, TEST_PATH, &labels, &[("labels", (2, 54, 0))], 6);
        return;
    };
    assert!(COMMANDS.contains(&command.as_str()));
    let twin = TwinRepos::init(&format!("interactive-twin-{command}"));
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        commit_file(path, "base", "base\n", "base");
        commit_file(path, "one", "one\n", "one");
        commit_file(path, "two", "two\n", "two");
        let first = real_git(path, &["rev-parse", "HEAD~1"]);
        let second = real_git(path, &["rev-parse", "HEAD"]);
        let todo = match command.as_str() {
            "exec" => {
                format!("break\npick {first}\nexec printf ran > exec-record\npick {second}\n")
            }
            "break" => format!("break\npick {first}\nbreak\npick {second}\n"),
            "labels" => format!(
                "break\nlabel base\npick {first}\nlabel one\nreset base\npick {second}\nmerge -C {second} one\n"
            ),
            _ => format!("break\npick {first}\n{command} {second}\n"),
        };
        let repo = Repository::open(path).unwrap();
        let editor = repo.path().join("todo-editor");
        crate::common::script_fixture::write_executable(
            &editor,
            "#!/bin/sh\nprintf '%s' \"$GITVANE_TEST_TODO\" > \"$1\"\n",
        );
        let mut start = std::process::Command::new("git");
        start.arg("-C").arg(path).args(["rebase", "-i", "HEAD~2"]);
        crate::common::git_twin::apply_fixed_environment(&mut start);
        let output = start
            .env("GIT_SEQUENCE_EDITOR", &editor)
            .env("GITVANE_TEST_TODO", todo)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(repo.path().join("rebase-merge").is_dir());
    }
    let path = twin.gitvane_path.to_str().unwrap();
    let before = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let control = real_git_output(&twin.git_path, &["rebase", "--continue"]);
    let result = continue_native_rebase(
        path,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    if matches!(command.as_str(), "edit" | "break") {
        assert!(twin.gitvane.path().join("rebase-merge").is_dir());
        assert!(control.status.success());
        result.unwrap();
        real_git(&twin.git_path, &["rebase", "--continue"]);
        continue_native_rebase(
            path,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .unwrap();
    } else if command == "reword" {
        assert!(control.status.success());
        assert!(result.is_err(), "a reword needs an editor");
        real_git(&twin.gitvane_path, &["rebase", "--continue"]);
    } else {
        assert!(control.status.success(), "{}", String::from_utf8_lossy(&control.stderr));
        result.unwrap();
    }
    assert_ne!(before, real_git(&twin.git_path, &["rev-parse", "HEAD"]));
    assert_complete_snapshot(&twin);
}

#[test]
fn abort_after_each_of_three_conflicts_restores_the_original_tip() {
    const MARKER: &str = "GITVANE_REBASE_ABORT_TWIN";
    const TEST_PATH: &str =
        "rebase_twin::abort_after_each_of_three_conflicts_restores_the_original_tip";
    let Ok(case) = std::env::var(MARKER) else {
        let labels: Vec<String> = ["git", "gitvane"]
            .into_iter()
            .flat_map(|origin| (1..=3).map(move |stop| format!("{origin}-{stop}")))
            .collect();
        assert_all_cases_succeeded(MARKER, TEST_PATH, &labels, &[], labels.len());
        return;
    };
    let (origin, stop) = case.split_once('-').unwrap();
    let stop: usize = stop.parse().unwrap();
    let twin = TwinRepos::init(&format!("abort-twin-{case}"));
    let files = ["a", "b", "c"];
    for path in [&twin.gitvane_path, &twin.git_path] {
        prepare_repository(path);
        for name in files {
            commit_file(path, name, "base\n", "base");
        }
        real_git(path, &["branch", "upstream"]);
        for name in files {
            commit_file(path, name, "topic\n", name);
        }
        real_git(path, &["checkout", "-q", "upstream"]);
        for name in files {
            fs::write(path.join(name), "upstream\n").unwrap();
        }
        real_git(path, &["add", "."]);
        real_git(path, &["commit", "-qm", "upstream"]);
        real_git(path, &["checkout", "-q", "main"]);
    }
    let path = twin.gitvane_path.to_str().unwrap();
    let original = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let upstream = real_git(&twin.git_path, &["rev-parse", "upstream"]);
    assert!(!real_git_output(&twin.git_path, &["rebase", &upstream]).status.success());
    if origin == "gitvane" {
        assert!(
            run_native_rebase(
                path,
                &upstream,
                &original,
                GitEnvironmentPolicy::HonourCaller,
                StructuralPolicy::Disabled
            )
            .is_err()
        );
    } else {
        assert!(!real_git_output(&twin.gitvane_path, &["rebase", &upstream]).status.success());
    }
    for name in files.iter().take(stop - 1) {
        for path in [&twin.gitvane_path, &twin.git_path] {
            fs::write(path.join(name), "resolved\n").unwrap();
            real_git(path, &["add", name]);
        }
        assert!(!real_git_output(&twin.git_path, &["rebase", "--continue"]).status.success());
        if origin == "gitvane" {
            assert!(
                !real_git_output(&twin.gitvane_path, &["rebase", "--continue"]).status.success()
            );
        } else {
            assert!(
                continue_native_rebase(
                    path,
                    GitEnvironmentPolicy::HonourCaller,
                    StructuralPolicy::Disabled
                )
                .is_err()
            );
        }
    }
    assert_complete_snapshot(&twin);
    real_git(&twin.git_path, &["rebase", "--abort"]);
    if origin == "gitvane" {
        real_git(&twin.gitvane_path, &["rebase", "--abort"]);
    } else {
        abort_native_rebase(path, GitEnvironmentPolicy::HonourCaller).unwrap();
    }
    assert_eq!(real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]), original);
    assert_complete_snapshot(&twin);
}

#[test]
fn continue_refuses_when_an_unrelated_file_is_left_unstaged() {
    let twin = TwinRepos::init("rebase-unstaged-edit");
    let path = &twin.gitvane_path;
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    commit_file(path, "other", "base\n", "other-base");
    real_git(path, &["branch", "upstream"]);
    commit_file(path, "file", "topic\n", "topic");
    real_git(path, &["checkout", "-q", "upstream"]);
    commit_file(path, "file", "upstream\n", "upstream");
    real_git(path, &["checkout", "-q", "main"]);
    let path_str = path.to_str().unwrap();
    let upstream = real_git(path, &["rev-parse", "upstream"]);
    let original = real_git(path, &["rev-parse", "HEAD"]);
    assert!(
        run_native_rebase(
            path_str,
            &upstream,
            &original,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled
        )
        .is_err()
    );
    fs::write(path.join("file"), "resolved\n").unwrap();
    real_git(path, &["add", "file"]);
    fs::write(path.join("other"), "unstaged edit\n").unwrap();
    let result = continue_native_rebase(
        path_str,
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    );
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(path.join("other")).unwrap(), "unstaged edit\n");
}

fn cousin_fixture(path: &Path, onto: bool, rebase_cousins: bool) {
    prepare_repository(path);
    commit_file(path, "a", "a\n", "A");
    real_git(path, &["branch", "cousin"]);
    if onto {
        real_git(path, &["checkout", "-qb", "newbase"]);
        commit_file(path, "n", "n\n", "N");
        real_git(path, &["checkout", "-q", "main"]);
    }
    commit_file(path, "b", "b\n", "B");
    real_git(path, &["branch", "upstream"]);
    real_git(path, &["checkout", "-qb", "topic"]);
    commit_file(path, "c", "c\n", "C");
    commit_file(path, "d", "d\n", "D");
    real_git(path, &["checkout", "-q", "cousin"]);
    commit_file(path, "x", "x\n", "X");
    real_git(path, &["checkout", "-q", "topic"]);
    real_git(path, &["merge", "-q", "--no-ff", "-m", "M merges cousin", "cousin"]);
    commit_file(path, "e", "e\n", "E");
    let value = if rebase_cousins { "rebase-cousins" } else { "true" };
    real_git(path, &["config", "rebase.rebaseMerges", value]);
}

const COUSIN_CHILD: &str = "GITVANE_COUSIN_TWIN_CASE";
const COUSIN_TEST: &str =
    "rebase_twin::rebase_merges_keeps_a_cousin_parent_unless_rebase_cousins_is_set";
const COUSIN_CASES: &[&str] = &[
    "cousin-plain-no-rebase-cousins",
    "cousin-plain-rebase-cousins",
    "cousin-onto-no-rebase-cousins",
    "cousin-onto-rebase-cousins",
];

// NGG-4248: rebase.rebaseMerges is newer than the engine's git 2.39, which
// silently ignores the config, so the control side pins the mode via the
// CLI flag instead; GitVane keeps reading the config.
#[test]
fn rebase_merges_keeps_a_cousin_parent_unless_rebase_cousins_is_set() {
    let Ok(label) = std::env::var(COUSIN_CHILD) else {
        let labels: Vec<String> = COUSIN_CASES.iter().map(|case| case.to_string()).collect();
        assert_all_cases_succeeded(COUSIN_CHILD, COUSIN_TEST, &labels, &[], 4);
        return;
    };
    assert!(COUSIN_CASES.contains(&label.as_str()));
    let onto = label.contains("onto");
    let rebase_cousins = !label.ends_with("no-rebase-cousins");
    let mode = if rebase_cousins { "rebase-cousins" } else { "no-rebase-cousins" };
    let rebase_merges_flag = format!("--rebase-merges={mode}");
    let twin = TwinRepos::init(&label);
    for path in [&twin.gitvane_path, &twin.git_path] {
        cousin_fixture(path, onto, rebase_cousins);
    }
    let upstream = real_git(&twin.git_path, &["rev-parse", "upstream"]);
    let old = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let result = if onto {
        let newbase = real_git(&twin.git_path, &["rev-parse", "newbase"]);
        let control = real_git_output(
            &twin.git_path,
            &["rebase", &rebase_merges_flag, "--onto", &newbase, &upstream],
        );
        assert!(control.status.success(), "{}", String::from_utf8_lossy(&control.stderr));
        run_native_rebase_onto(
            twin.gitvane_path.to_str().expect("utf-8 path"),
            &upstream,
            &newbase,
            &old,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
    } else {
        let control = real_git_output(&twin.git_path, &["rebase", &rebase_merges_flag, &upstream]);
        assert!(control.status.success(), "{}", String::from_utf8_lossy(&control.stderr));
        run_native_rebase(
            twin.gitvane_path.to_str().expect("utf-8 path"),
            &upstream,
            &old,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
    };
    assert!(result.is_ok(), "{label}: {result:?}");
    assert_replayed_merges_match(&twin);
}
