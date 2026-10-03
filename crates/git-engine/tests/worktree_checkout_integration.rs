#![cfg(unix)]

use std::{path::Path, process::Command};

use crate::common::script_fixture;

const FILTERED_FILE: &str = "payload.bin";
const FILTERED_CONTENT: &str = "smudged\n";
const HOOK_RECORD: &str = "post-checkout.args";
const EXPECTED_ADD_PATH_COUNT: usize = 3;
const EXPECTED_HOOK_LOCATION_COUNT: usize = 2;
const GIT: &str = "git";
const REDIRECTED_WORKTREE: &str = "redirected";
const REDIRECTED_BRANCH: &str = "redirected-branch";
const REDIRECTED_MARKER: &str = "redirected-hook.args";
const FAILED_HOOK_FILE: &str = "hook-created.txt";
const FAILED_HOOK_CONTENT: &str = "preserve me\n";
const HOOK_OUTPUT_BYTES: usize = 8_388_608;
const MAX_HOOK_DIAGNOSTIC_BYTES: usize = 4096;

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new(GIT).arg("-C").arg(directory).args(args).output().expect("git runs");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("tempdir exists");
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(root.path(), &["config", "user.email", "test@example.test"]);
    git(root.path(), &["config", "filter.fixture.clean", "sed s/smudged/clean/"]);
    git(root.path(), &["config", "filter.fixture.smudge", "sed s/clean/smudged/"]);
    std::fs::write(root.path().join(".gitattributes"), "*.bin filter=fixture\n")
        .expect("attributes are writable");
    std::fs::write(root.path().join(FILTERED_FILE), "clean\n").expect("payload is writable");
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "initial"]);
    let hooks = root.path().join("custom-hooks");
    std::fs::create_dir(&hooks).expect("hook directory is creatable");
    let hook = hooks.join("post-checkout");
    script_fixture::write_executable(
        &hook,
        "#!/bin/sh\nprintf '%s|%s|%s|' \"$1\" \"$2\" \"$3\" > post-checkout.args\nif git symbolic-ref -q HEAD >/dev/null; then printf 'attached\\n' >> post-checkout.args; else printf 'detached\\n' >> post-checkout.args; fi\n",
    );
    git(root.path(), &["config", "core.hooksPath", hooks.to_str().expect("UTF-8 path")]);
    root
}

#[test]
fn every_add_path_matches_git_checkout_filters_and_post_checkout_hook() {
    let root = fixture();
    let root_path = root.path().canonicalize().expect("fixture path is canonicalizable");
    let repo_path = root_path.to_str().expect("UTF-8 path");
    let cases = ["existing", "from-start", "revision"];
    assert_eq!(cases.len(), EXPECTED_ADD_PATH_COUNT);
    assert!(!cases.is_empty());

    for case in cases {
        let baseline_name = format!("baseline-{case}");
        let baseline = root_path.join(&baseline_name);
        let baseline_path = baseline.to_str().expect("UTF-8 path");
        match case {
            "existing" | "from-start" => {
                git(
                    &root_path,
                    &["worktree", "add", "-q", "-b", &baseline_name, baseline_path, "HEAD"],
                );
            }
            "revision" => {
                git(&root_path, &["worktree", "add", "-q", "--detach", baseline_path, "HEAD"]);
            }
            _ => unreachable!(),
        }

        let actual_name = format!("actual-{case}");
        let actual_path = root_path.join(&actual_name);
        let actual_path_str = actual_path.to_str().expect("UTF-8 path");
        let state = match case {
            "existing" => {
                let repo = git2::Repository::open(&root_path).expect("repo opens");
                let head =
                    repo.head().expect("HEAD exists").peel_to_commit().expect("commit exists");
                repo.branch(&actual_name, &head, false).expect("branch is created");
                git_engine::add_worktree(
                    repo_path,
                    &actual_name,
                    &actual_name,
                    &actual_name,
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                )
            }
            "from-start" => git_engine::add_worktree_from_start(
                repo_path,
                &actual_name,
                &actual_name,
                &actual_name,
                "HEAD",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            "revision" => git_engine::add_worktree_at_revision(
                repo_path,
                &actual_name,
                &actual_name,
                "HEAD",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            _ => unreachable!(),
        }
        .expect("GitVane worktree is created");
        assert_eq!(state.worktree.path, actual_path_str);
        assert_eq!(
            std::fs::read_to_string(actual_path.join(FILTERED_FILE)).expect("payload exists"),
            FILTERED_CONTENT
        );
        assert_eq!(
            std::fs::read_to_string(actual_path.join(FILTERED_FILE)).expect("payload exists"),
            std::fs::read_to_string(baseline.join(FILTERED_FILE)).expect("baseline payload exists")
        );
        assert_eq!(
            std::fs::read_to_string(actual_path.join(HOOK_RECORD)).expect("hook ran"),
            std::fs::read_to_string(baseline.join(HOOK_RECORD)).expect("baseline hook ran")
        );
    }
}

#[test]
fn failed_post_checkout_keeps_created_files_and_registered_worktrees_like_git() {
    let root = tempfile::tempdir().expect("tempdir exists");
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(root.path(), &["config", "user.email", "test@example.test"]);
    std::fs::write(root.path().join("file.txt"), "committed\n").expect("file is writable");
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "initial"]);
    let hooks = root.path().join("custom-hooks");
    std::fs::create_dir(&hooks).expect("hook directory is creatable");
    script_fixture::write_executable(
        &hooks.join("post-checkout"),
        "#!/bin/sh\nprintf 'preserve me\\n' > hook-created.txt\nexit 1\n",
    );
    git(root.path(), &["config", "core.hooksPath", hooks.to_str().expect("UTF-8 path")]);
    let repo = git2::Repository::open(root.path()).expect("repository opens");
    let commit = repo.head().expect("HEAD exists").peel_to_commit().expect("commit exists");
    let cases = ["existing", "from-start", "revision"];
    assert_eq!(cases.len(), EXPECTED_ADD_PATH_COUNT);
    assert!(!cases.is_empty());

    for case in cases {
        let baseline_name = format!("baseline-{case}");
        let actual_name = format!("actual-{case}");
        let baseline_path = root.path().join(&baseline_name);
        let actual_path = root.path().join(&actual_name);
        let baseline_path_str = baseline_path.to_str().expect("UTF-8 baseline path");
        if case == "existing" {
            repo.branch(&baseline_name, &commit, false).expect("baseline branch is created");
            repo.branch(&actual_name, &commit, false).expect("actual branch is created");
        }
        let baseline_args: Vec<&str> = match case {
            "existing" => vec!["worktree", "add", "-q", baseline_path_str, &baseline_name],
            "from-start" => {
                vec!["worktree", "add", "-q", "-b", &baseline_name, baseline_path_str, "HEAD"]
            }
            "revision" => {
                vec!["worktree", "add", "-q", "--detach", baseline_path_str, "HEAD"]
            }
            _ => unreachable!(),
        };
        let baseline = Command::new(GIT)
            .arg("-C")
            .arg(root.path())
            .args(&baseline_args)
            .output()
            .expect("stock git runs");
        assert!(!baseline.status.success(), "stock git reports the failed hook");
        assert_eq!(
            std::fs::read_to_string(baseline_path.join(FAILED_HOOK_FILE))
                .expect("stock git preserves the hook file"),
            FAILED_HOOK_CONTENT
        );
        repo.find_worktree(&baseline_name).expect("stock git keeps the worktree registered");

        let actual = match case {
            "existing" => git_engine::add_worktree(
                root.path().to_str().expect("UTF-8 repository path"),
                &actual_name,
                &actual_name,
                &actual_name,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            "from-start" => git_engine::add_worktree_from_start(
                root.path().to_str().expect("UTF-8 repository path"),
                &actual_name,
                &actual_name,
                &actual_name,
                "HEAD",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            "revision" => git_engine::add_worktree_at_revision(
                root.path().to_str().expect("UTF-8 repository path"),
                &actual_name,
                &actual_name,
                "HEAD",
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ),
            _ => unreachable!(),
        };
        actual.expect_err("GitVane reports the failed hook");
        assert_eq!(
            std::fs::read_to_string(actual_path.join(FAILED_HOOK_FILE))
                .expect("GitVane preserves the hook file"),
            FAILED_HOOK_CONTENT
        );
        repo.find_worktree(&actual_name).expect("GitVane keeps the worktree registered");
        let actual_repo = git2::Repository::open(&actual_path).expect("created worktree opens");
        let baseline_repo = git2::Repository::open(&baseline_path).expect("stock worktree opens");
        assert_eq!(
            actual_repo.head_detached().expect("created HEAD is readable"),
            baseline_repo.head_detached().expect("stock HEAD is readable")
        );
        if case != "revision" {
            repo.find_branch(&actual_name, git2::BranchType::Local)
                .expect("created worktree branch is preserved");
        }
    }
}

#[test]
fn failed_post_checkout_drains_unbounded_output_and_caps_diagnostics() {
    let root = tempfile::tempdir().expect("tempdir exists");
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(root.path(), &["config", "user.email", "test@example.test"]);
    std::fs::write(root.path().join("file.txt"), "content\n").expect("file is writable");
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "initial"]);
    let hooks = root.path().join("custom-hooks");
    std::fs::create_dir(&hooks).expect("hook directory is creatable");
    let hook =
        format!("#!/bin/sh\nhead -c {HOOK_OUTPUT_BYTES} /dev/zero | tr '\\000' x >&2\nexit 1\n");
    script_fixture::write_executable(&hooks.join("post-checkout"), &hook);
    git(root.path(), &["config", "core.hooksPath", hooks.to_str().expect("UTF-8 path")]);

    let error = git_engine::add_worktree_from_start(
        root.path().to_str().expect("UTF-8 repository path"),
        "large-hook-output",
        "large-hook-output",
        "large-hook-output",
        "HEAD",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("failed post-checkout hook is reported");
    match error {
        shared_errors::Error::Worktree { detail, .. } => {
            assert_eq!(detail.len(), MAX_HOOK_DIAGNOSTIC_BYTES);
            assert!(detail.bytes().all(|byte| byte == b'x'));
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn default_and_relative_hook_paths_run_with_worktree_git_environment() {
    let root = tempfile::tempdir().expect("tempdir exists");
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(root.path(), &["config", "user.email", "test@example.test"]);
    std::fs::write(root.path().join("file.txt"), "content\n").expect("file is writable");
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-qm", "initial"]);
    let repo = git2::Repository::open(root.path()).expect("repository opens");
    let expected_oid = repo.head().expect("HEAD exists").target().expect("HEAD has target");
    let default_hooks = repo.commondir().join("hooks");
    let relative_hooks = root.path().join("shared-hooks");
    std::fs::create_dir_all(&default_hooks).expect("default hooks directory exists");
    std::fs::create_dir(&relative_hooks).expect("relative hooks directory exists");
    let cases = [("default", default_hooks), ("relative", relative_hooks)];
    assert_eq!(cases.len(), EXPECTED_HOOK_LOCATION_COUNT);
    for (name, hooks) in cases {
        if name == "relative" {
            git(root.path(), &["config", "core.hooksPath", "../shared-hooks"]);
        }
        let hook = hooks.join("post-checkout");
        script_fixture::write_executable(
            &hook,
            "#!/bin/sh\nprintf '%s|%s|%s|%s|%s' \"$1\" \"$2\" \"$3\" \"$(git rev-parse --is-inside-work-tree)\" \"$(pwd)\" > hook.args\n",
        );
        let worktree_name = format!("linked-{name}");
        let state = git_engine::add_worktree_from_start(
            root.path().to_str().expect("UTF-8 repository path"),
            &worktree_name,
            &worktree_name,
            &worktree_name,
            "HEAD",
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("worktree is created");
        let worktree_path = Path::new(&state.worktree.path);
        assert_eq!(
            std::fs::read_to_string(worktree_path.join("hook.args")).expect("hook ran"),
            format!("{}|{expected_oid}|1|true|{}", git2::Oid::ZERO_SHA1, worktree_path.display())
        );
    }
}

#[test]
fn checkout_and_hook_use_created_gitdir_after_git_file_replacement() {
    let root = fixture();
    let alternate = tempfile::tempdir().expect("alternate repository directory exists");
    git(alternate.path(), &["init", "-q", "-b", "main"]);
    let root_path = root.path().canonicalize().expect("fixture path is canonicalizable");
    let worktree_path = root_path.join(REDIRECTED_WORKTREE);
    let alternate_git_dir = alternate.path().join(".git");
    let filter = root_path.join("replace-git-file.sh");
    script_fixture::write_executable(
        &filter,
        &format!(
            "#!/bin/sh\nset -e\nif [ ! -f '{worktree}/.git.saved' ]; then mv '{worktree}/.git' '{worktree}/.git.saved'; printf 'gitdir: %s\\n' '{alternate}' > '{worktree}/.git'; fi\nsed s/clean/smudged/\n",
            worktree = worktree_path.display(),
            alternate = alternate_git_dir.display(),
        ),
    );
    git(&root_path, &["config", "filter.fixture.smudge", &format!("sh '{}'", filter.display())]);
    let hook = root_path.join("custom-hooks/post-checkout");
    script_fixture::write_executable(
        &hook,
        &format!(
            "#!/bin/sh\nset -e\nprintf '%s|%s' \"$GIT_DIR\" \"$(git rev-parse --verify HEAD)\" > '{worktree}/{marker}'\nmv '{worktree}/.git.saved' '{worktree}/.git'\n",
            worktree = worktree_path.display(),
            marker = REDIRECTED_MARKER,
        ),
    );
    let repo = git2::Repository::open(&root_path).expect("repository opens");
    let expected_oid = repo.head().expect("HEAD exists").target().expect("HEAD has target");
    let state = git_engine::add_worktree_from_start(
        root_path.to_str().expect("UTF-8 repository path"),
        REDIRECTED_WORKTREE,
        REDIRECTED_WORKTREE,
        REDIRECTED_BRANCH,
        "HEAD",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree is created despite Git file replacement");
    assert_eq!(state.worktree.path, worktree_path.to_str().expect("UTF-8 worktree path"));
    assert_eq!(
        std::fs::read_to_string(worktree_path.join(REDIRECTED_MARKER)).expect("original hook ran"),
        format!(
            "{}|{expected_oid}",
            repo.commondir().join("worktrees").join(REDIRECTED_WORKTREE).display()
        )
    );
    assert_eq!(
        std::fs::read_to_string(worktree_path.join(FILTERED_FILE)).expect("payload exists"),
        FILTERED_CONTENT
    );
}
