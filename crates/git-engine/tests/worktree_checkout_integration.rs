#![cfg(unix)]

use std::{path::Path, process::Command};

const FILTERED_FILE: &str = "payload.bin";
const FILTERED_CONTENT: &str = "smudged\n";
const HOOK_RECORD: &str = "post-checkout.args";
const EXPECTED_ADD_PATH_COUNT: usize = 3;
const EXPECTED_HOOK_LOCATION_COUNT: usize = 2;
const GIT: &str = "git";
const REDIRECTED_WORKTREE: &str = "redirected";
const REDIRECTED_BRANCH: &str = "redirected-branch";
const REDIRECTED_MARKER: &str = "redirected-hook.args";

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
    std::fs::write(
        &hook,
        "#!/bin/sh\nprintf '%s|%s|%s|' \"$1\" \"$2\" \"$3\" > post-checkout.args\nif git symbolic-ref -q HEAD >/dev/null; then printf 'attached\\n' >> post-checkout.args; else printf 'detached\\n' >> post-checkout.args; fi\n",
    )
    .expect("hook is writable");
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(&hook).expect("hook metadata exists").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&hook, permissions).expect("hook is executable");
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
                git_engine::add_worktree(repo_path, &actual_name, &actual_name, &actual_name)
            }
            "from-start" => git_engine::add_worktree_from_start(
                repo_path,
                &actual_name,
                &actual_name,
                &actual_name,
                "HEAD",
            ),
            "revision" => {
                git_engine::add_worktree_at_revision(repo_path, &actual_name, &actual_name, "HEAD")
            }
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
        std::fs::write(
            &hook,
            "#!/bin/sh\nprintf '%s|%s|%s|%s|%s' \"$1\" \"$2\" \"$3\" \"$(git rev-parse --is-inside-work-tree)\" \"$(pwd)\" > hook.args\n",
        )
        .expect("hook is writable");
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(&hook).expect("hook exists").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&hook, permissions).expect("hook is executable");
        let worktree_name = format!("linked-{name}");
        let state = git_engine::add_worktree_from_start(
            root.path().to_str().expect("UTF-8 repository path"),
            &worktree_name,
            &worktree_name,
            &worktree_name,
            "HEAD",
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
    std::fs::write(
        &filter,
        format!(
            "#!/bin/sh\nset -e\nif [ ! -f '{worktree}/.git.saved' ]; then mv '{worktree}/.git' '{worktree}/.git.saved'; printf 'gitdir: %s\\n' '{alternate}' > '{worktree}/.git'; fi\nsed s/clean/smudged/\n",
            worktree = worktree_path.display(),
            alternate = alternate_git_dir.display(),
        ),
    )
    .expect("filter script is writable");
    git(&root_path, &["config", "filter.fixture.smudge", &format!("sh '{}'", filter.display())]);
    let hook = root_path.join("custom-hooks/post-checkout");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nset -e\nprintf '%s|%s' \"$GIT_DIR\" \"$(git rev-parse --verify HEAD)\" > '{worktree}/{marker}'\nmv '{worktree}/.git.saved' '{worktree}/.git'\n",
            worktree = worktree_path.display(),
            marker = REDIRECTED_MARKER,
        ),
    )
    .expect("hook is writable");
    let repo = git2::Repository::open(&root_path).expect("repository opens");
    let expected_oid = repo.head().expect("HEAD exists").target().expect("HEAD has target");
    let state = git_engine::add_worktree_from_start(
        root_path.to_str().expect("UTF-8 repository path"),
        REDIRECTED_WORKTREE,
        REDIRECTED_WORKTREE,
        REDIRECTED_BRANCH,
        "HEAD",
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
