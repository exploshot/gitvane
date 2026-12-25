use std::path::{Path, PathBuf};
use std::process::Command;

use git2::{Oid, Repository};

pub const AUTHOR_NAME: &str = "Twin Author";
pub const AUTHOR_EMAIL: &str = "twin-author@example.test";
pub const COMMITTER_NAME: &str = "Twin Committer";
pub const COMMITTER_EMAIL: &str = "twin-committer@example.test";
pub const FIXED_AUTHOR_DATE: &str = "2026-01-02T03:04:05+00:00";
pub const FIXED_COMMITTER_DATE: &str = "2026-01-02T03:04:06+00:00";
const NULL_DEVICE: &str = "/dev/null";

pub struct TwinRepos {
    pub gitvane_path: PathBuf,
    pub gitvane: Repository,
    pub git_path: PathBuf,
    pub git: Repository,
}

fn init_deterministic(path: &Path) -> Repository {
    std::fs::create_dir_all(path).expect("twin directory");
    let repository = Repository::init(path).expect("twin init");
    let mut config = repository.config().expect("twin config");
    config.set_str("user.name", COMMITTER_NAME).expect("configure name");
    config.set_str("user.email", COMMITTER_EMAIL).expect("configure email");
    config.set_bool("commit.gpgsign", false).expect("disable signing");
    config.set_bool("gc.auto", false).expect("disable gc.auto");
    config.set_str("core.hooksPath", NULL_DEVICE).expect("disable ambient hooks");
    config.set_str("init.defaultBranch", "main").expect("default branch");
    repository
}

impl TwinRepos {
    pub fn init(name: &str) -> Self {
        let root = test_support::scratch_repo_path(name);
        let gitvane_path = root.join("gitvane");
        let git_path = root.join("git");
        let gitvane = init_deterministic(&gitvane_path);
        let git = init_deterministic(&git_path);
        Self { gitvane_path, gitvane, git_path, git }
    }
}

impl Drop for TwinRepos {
    fn drop(&mut self) {
        let root = self.gitvane_path.parent().map(Path::to_path_buf);
        if let Some(root) = root {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

pub fn real_git(path: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(path);
    command.args(args);
    apply_fixed_environment(&mut command);
    let output = command.output().expect("real git invocation");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim_end().to_owned()
}

pub fn real_git_output(path: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new("git");
    command.arg("-C").arg(path);
    command.args(args);
    apply_fixed_environment(&mut command);
    command.output().expect("real git invocation")
}

pub fn apply_fixed_environment(command: &mut Command) {
    command
        .env("GIT_AUTHOR_NAME", AUTHOR_NAME)
        .env("GIT_AUTHOR_EMAIL", AUTHOR_EMAIL)
        .env("GIT_AUTHOR_DATE", FIXED_AUTHOR_DATE)
        .env("GIT_COMMITTER_NAME", COMMITTER_NAME)
        .env("GIT_COMMITTER_EMAIL", COMMITTER_EMAIL)
        .env("GIT_COMMITTER_DATE", FIXED_COMMITTER_DATE)
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE);
}

pub fn spawn_gitvane_child(
    marker_env: &str,
    case: &str,
    exact_test_path: &str,
) -> std::process::Output {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.args(["--exact", exact_test_path, "--nocapture"]).env(marker_env, case);
    apply_fixed_environment(&mut command);
    command.output().expect("gitvane child execution")
}

pub fn assert_child_succeeded(output: &std::process::Output) {
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn ref_listing(path: &Path) -> Vec<(String, String)> {
    let output = real_git_output(path, &["show-ref"]);
    let text = String::from_utf8_lossy(&output.stdout);
    let mut listing: Vec<(String, String)> = text
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(oid, name)| (name.to_owned(), oid.to_owned()))
        .collect();
    listing.sort();
    listing
}

pub fn assert_refs_match(twin: &TwinRepos) {
    assert_eq!(ref_listing(&twin.gitvane_path), ref_listing(&twin.git_path), "refs diverged");
}

pub fn assert_head_matches(twin: &TwinRepos) {
    let gitvane_head = real_git(&twin.gitvane_path, &["symbolic-ref", "-q", "--short", "HEAD"]);
    let git_head = real_git(&twin.git_path, &["symbolic-ref", "-q", "--short", "HEAD"]);
    assert_eq!(gitvane_head, git_head, "HEAD symbolic target diverged");
    let gitvane_oid = real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]);
    let git_oid = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    assert_eq!(gitvane_oid, git_oid, "HEAD target diverged");
}

fn reflog_entries(path: &Path, name: &str) -> Vec<String> {
    real_git(path, &["log", "-g", "--format=%gs", name]).lines().map(str::to_owned).collect()
}

pub fn assert_reflog_matches(twin: &TwinRepos, name: &str) {
    assert_eq!(
        reflog_entries(&twin.gitvane_path, name),
        reflog_entries(&twin.git_path, name),
        "reflog for {name} diverged"
    );
}

fn index_listing(path: &Path) -> Vec<String> {
    let mut entries: Vec<String> =
        real_git(path, &["ls-files", "--stage"]).lines().map(str::to_owned).collect();
    entries.extend(real_git(path, &["ls-files", "-v"]).lines().map(str::to_owned));
    entries
}

pub fn assert_index_matches(twin: &TwinRepos) {
    assert_eq!(
        index_listing(&twin.gitvane_path),
        index_listing(&twin.git_path),
        "index stages or flags diverged"
    );
}

fn worktree_listing(path: &Path) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for relative in real_git(path, &["ls-files"]).lines() {
        let absolute = path.join(relative);
        let metadata = std::fs::symlink_metadata(&absolute).expect("worktree entry metadata");
        let mode = describe_mode(&metadata);
        let content = if metadata.is_symlink() {
            std::fs::read_link(&absolute).expect("symlink target").to_string_lossy().into_owned()
        } else {
            String::from_utf8_lossy(&std::fs::read(&absolute).expect("worktree file contents"))
                .into_owned()
        };
        entries.push((format!("{relative}:{mode}"), content));
    }
    entries
}

#[cfg(unix)]
fn describe_mode(metadata: &std::fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    if metadata.is_symlink() {
        "symlink".to_owned()
    } else {
        format!("{:o}", metadata.permissions().mode() & 0o777)
    }
}

#[cfg(not(unix))]
fn describe_mode(metadata: &std::fs::Metadata) -> String {
    let _ = metadata;
    "n/a".to_owned()
}

pub fn assert_worktree_matches(twin: &TwinRepos) {
    assert_eq!(
        worktree_listing(&twin.gitvane_path),
        worktree_listing(&twin.git_path),
        "working tree files diverged"
    );
}

const STATE_FILES: &[&str] = &[
    "MERGE_HEAD",
    "MERGE_MODE",
    "MERGE_MSG",
    "MERGE_RR",
    "SQUASH_MSG",
    "MERGE_AUTOSTASH",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "ORIG_HEAD",
];

fn read_state_file(path: &Path, file: &str) -> Option<Vec<u8>> {
    std::fs::read(path.join(".git").join(file)).ok()
}

pub fn assert_state_files_match(twin: &TwinRepos) {
    for file in STATE_FILES {
        assert_eq!(
            read_state_file(&twin.gitvane_path, file),
            read_state_file(&twin.git_path, file),
            "state file {file} diverged"
        );
    }
}

pub fn assert_sequencer_matches(twin: &TwinRepos) {
    for file in ["head", "todo", "abort-safety", "opts"] {
        assert_eq!(
            read_state_file(&twin.gitvane_path, &format!("sequencer/{file}")),
            read_state_file(&twin.git_path, &format!("sequencer/{file}")),
            "sequencer file {file} diverged"
        );
    }
}

pub fn assert_commits_match(twin: &TwinRepos, gitvane_oid: Oid, git_oid: Oid) {
    let gitvane_commit =
        twin.gitvane.find_commit(gitvane_oid).expect("gitvane twin commit missing");
    let git_commit = twin.git.find_commit(git_oid).expect("git twin commit missing");
    assert_eq!(gitvane_commit.tree_id(), git_commit.tree_id(), "commit tree diverged");
    assert_eq!(
        gitvane_commit.parent_ids().collect::<Vec<_>>(),
        git_commit.parent_ids().collect::<Vec<_>>(),
        "commit parents diverged"
    );
    assert_eq!(gitvane_commit.message_raw(), git_commit.message_raw(), "commit message diverged");
    assert_eq!(
        gitvane_commit.author().to_string(),
        git_commit.author().to_string(),
        "author diverged"
    );
    assert_eq!(
        gitvane_commit.committer().to_string(),
        git_commit.committer().to_string(),
        "committer diverged"
    );
    assert_eq!(gitvane_commit.id(), git_commit.id(), "commit object is not byte-identical");
}

pub fn assert_identical(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_head_matches(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
    assert_state_files_match(twin);
}
