use std::{collections::BTreeMap, fs, path::Path};

use git_engine::{
    GitEnvironmentPolicy, StructuralPolicy, abort_native_rebase, continue_native_rebase,
    run_native_rebase, run_native_rebase_alone, run_native_rebase_onto, skip_native_rebase,
};
use git2::{ObjectType, Repository};

use crate::common::git_twin::{
    TwinRepos, assert_child_succeeded, assert_index_matches, assert_refs_match, real_git,
    real_git_output, spawn_gitvane_child,
};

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
];

pub(super) fn prepare_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
    real_git(path, &["config", "core.editor", "true"]);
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
        real_git(path, &["branch", "newbase", "upstream"]);
    }
    if case.starts_with("autostash") {
        fs::write(path.join("file"), "local edits\n").unwrap();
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
        for case in CASES {
            assert_child_succeeded(&spawn_gitvane_child(CHILD, case, TEST));
        }
        return;
    };
    assert!(CASES.contains(&case.as_str()));
    let twin = TwinRepos::init(&format!("rebase-twin-{case}"));
    fixture(&twin.gitvane_path, &case);
    fixture(&twin.git_path, &case);
    let old = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    let upstream = real_git(&twin.git_path, &["rev-parse", "upstream"]);
    let start_gitvane = !case.ends_with("git-us") && !case.starts_with("apply-");
    let control = if case == "alone" {
        real_git_output(
            &twin.git_path,
            &["-c", "rebase.updateRefs=false", "rebase", upstream.as_str()],
        )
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
            run_native_rebase_onto(
                twin.gitvane_path.to_str().unwrap(),
                &upstream,
                &upstream,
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

pub(super) fn assert_complete_snapshot(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_index_matches(twin);
    let left = Repository::open(&twin.gitvane_path).unwrap();
    let right = Repository::open(&twin.git_path).unwrap();
    assert_eq!(
        left.find_reference("HEAD").unwrap().symbolic_target_bytes(),
        right.find_reference("HEAD").unwrap().symbolic_target_bytes()
    );
    assert_eq!(left.head().unwrap().target(), right.head().unwrap().target());
    assert_eq!(snapshot(&twin.gitvane_path, false), snapshot(&twin.git_path, false));
    let left_state = snapshot(left.path(), true);
    let right_state = snapshot(right.path(), true);
    assert!(!right_state.is_empty());
    assert_eq!(left_state, right_state, "Git state files or reflogs diverged");
    let mut population = 0;
    for reference in right.references().unwrap() {
        let reference = reference.unwrap();
        let oid = reference.target().unwrap();
        let object = right.find_object(oid, None).unwrap();
        if object.kind() != Some(ObjectType::Commit) {
            continue;
        }
        let mut walk = right.revwalk().unwrap();
        walk.push(oid).unwrap();
        for oid in walk {
            let oid = oid.unwrap();
            let left_odb = left.odb().unwrap();
            let right_odb = right.odb().unwrap();
            assert_eq!(left_odb.read(oid).unwrap().data(), right_odb.read(oid).unwrap().data());
            population += 1;
        }
    }
    assert!(population > 0);
}

fn snapshot(root: &Path, admin: bool) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![std::path::PathBuf::new()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(root.join(&folder)).unwrap() {
            let entry = entry.unwrap();
            let path = folder.join(entry.file_name());
            if path == Path::new(".git")
                || (admin
                    && ["objects", "index", "hooks"].iter().any(|name| path == Path::new(name)))
            {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path()).unwrap();
            if metadata.is_dir() {
                pending.push(path);
                continue;
            }
            let bytes = if metadata.is_symlink() {
                fs::read_link(entry.path()).unwrap().as_os_str().as_encoded_bytes().to_vec()
            } else {
                fs::read(entry.path()).unwrap()
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                found.insert(
                    format!("{}:mode", path.display()),
                    format!("{:o}", metadata.permissions().mode() & 0o777).into_bytes(),
                );
            }
            found.insert(path.to_string_lossy().into_owned(), bytes);
        }
    }
    found
}

#[cfg(unix)]
#[test]
fn interactive_todos_started_by_git_continue_without_git() {
    const MARKER: &str = "GITVANE_INTERACTIVE_TWIN";
    const TEST_PATH: &str = "rebase_twin::interactive_todos_started_by_git_continue_without_git";
    const COMMANDS: &[&str] = &["edit", "reword", "squash", "fixup", "exec", "break", "labels"];
    let Ok(command) = std::env::var(MARKER) else {
        for command in COMMANDS {
            assert_child_succeeded(&spawn_gitvane_child(MARKER, command, TEST_PATH));
        }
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
        let _ = result;
        real_git(&twin.git_path, &["rebase", "--continue"]);
        continue_native_rebase(
            path,
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .unwrap();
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
        for origin in ["git", "gitvane"] {
            for stop in 1..=3 {
                assert_child_succeeded(&spawn_gitvane_child(
                    MARKER,
                    &format!("{origin}-{stop}"),
                    TEST_PATH,
                ));
            }
        }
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
