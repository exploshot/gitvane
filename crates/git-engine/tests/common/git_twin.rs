use std::collections::{BTreeMap, BTreeSet};
use std::fs;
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
    config.set_i64("gc.auto", 0).expect("disable gc.auto");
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
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_GRAFT_FILE",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_CEILING_DIRECTORIES",
        "GIT_SHALLOW_FILE",
        "GIT_REFLOG_ACTION",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_GLOBAL",
        "GIT_SEQUENCE_EDITOR",
        "GIT_TEMPLATE_DIR",
    ] {
        command.env_remove(name);
    }
    command
        .env("GIT_EDITOR", ":")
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
    if let Some(failure) = child_failure(output) {
        panic!("{failure}");
    }
}

pub fn child_failure(output: &std::process::Output) -> Option<String> {
    if output.status.success() {
        return None;
    }
    Some(format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

fn shown(bytes: &[u8]) -> String {
    bytes.escape_ascii().to_string()
}

fn assert_same_entries<K, V>(ours: &BTreeMap<K, V>, git: &BTreeMap<K, V>, what: &str)
where
    K: Ord + std::fmt::Debug,
    V: PartialEq + std::fmt::Debug,
{
    let mut different = Vec::new();
    for (key, value) in git {
        if ours.get(key) != Some(value) {
            different
                .push(format!("{key:?}\n  gitvane: {:?}\n  git:     {value:?}", ours.get(key)));
        }
    }
    for (key, value) in ours {
        if !git.contains_key(key) {
            different.push(format!("{key:?}\n  gitvane: {value:?}\n  git:     nothing"));
        }
    }
    assert!(different.is_empty(), "{what}\n{}", different.join("\n"));
}

#[derive(Debug, PartialEq, Eq)]
struct RefTargets {
    direct: Option<Oid>,
    symbolic: Option<String>,
}

const GITVANE_INTERNAL_REF_PREFIX: &[u8] = b"refs/ngg/";

fn ref_listing(path: &Path) -> BTreeMap<String, RefTargets> {
    let repo = Repository::open(path).expect("twin repository");
    let mut listing = BTreeMap::new();
    for reference in repo.references().expect("twin references") {
        let reference = reference.expect("twin reference");
        if reference.name_bytes().starts_with(GITVANE_INTERNAL_REF_PREFIX) {
            continue;
        }
        listing.insert(
            shown(reference.name_bytes()),
            RefTargets {
                direct: reference.target(),
                symbolic: reference.symbolic_target_bytes().map(shown),
            },
        );
    }
    listing
}

pub fn assert_refs_match(twin: &TwinRepos) {
    let ours = ref_listing(&twin.gitvane_path);
    let git = ref_listing(&twin.git_path);
    let mut what = "refs diverged".to_owned();
    for (name, targets) in &git {
        if ours.get(name).is_some_and(|found| found != targets) {
            for path in [&twin.gitvane_path, &twin.git_path] {
                what.push_str(&format!("\n{}\n", path.display()));
                what.push_str(&real_git(path, &["log", "-g", "-3", "--format=raw", "--raw", name]));
                what.push_str(&real_git(path, &["log", "-3", "-m", "--format=raw", "--raw", name]));
            }
        }
    }
    assert_same_entries(&ours, &git, &what);
}

pub fn assert_head_matches(twin: &TwinRepos) {
    let ours = twin.gitvane.find_reference("HEAD").expect("GitVane HEAD");
    let git = twin.git.find_reference("HEAD").expect("git HEAD");
    assert_eq!(ours.symbolic_target_bytes(), git.symbolic_target_bytes(), "symbolic HEAD");
    assert_eq!(ours.target(), git.target(), "direct HEAD");
    assert_eq!(
        twin.gitvane.head().expect("resolved GitVane HEAD").target(),
        twin.git.head().expect("resolved git HEAD").target(),
        "resolved HEAD"
    );
}

fn reflog_entries(path: &Path, name: &str) -> Option<Vec<u8>> {
    let repo = Repository::open(path).expect("reflog repository");
    read_optional(&repo.path().join("logs").join(name))
}

pub fn assert_reflog_matches(twin: &TwinRepos, name: &str) {
    assert_eq!(
        reflog_entries(&twin.gitvane_path, name).as_deref().map(shown),
        reflog_entries(&twin.git_path, name).as_deref().map(shown),
        "reflog for {name} diverged"
    );
}

fn index_listing(path: &Path) -> Vec<(Vec<u8>, u32, Oid, u16, u16)> {
    let repo = Repository::open(path).expect("index repository");
    repo.index()
        .expect("twin index")
        .iter()
        .map(|entry| (entry.path, entry.mode, entry.id, entry.flags & 0xf000, entry.flags_extended))
        .collect()
}

pub fn assert_index_matches(twin: &TwinRepos) {
    assert_eq!(
        index_listing(&twin.gitvane_path),
        index_listing(&twin.git_path),
        "index stages or flags diverged"
    );
}

fn worktree_listing(path: &Path) -> BTreeMap<PathBuf, (String, String)> {
    snapshot(path, path, false)
}

fn read_optional(path: &Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

fn normalise(bytes: Vec<u8>, root: &Path) -> Vec<u8> {
    let root = root.as_os_str().as_encoded_bytes();
    assert!(!root.is_empty());
    let mut result = Vec::new();
    let mut remaining = bytes.as_slice();
    while let Some(index) = remaining.windows(root.len()).position(|slice| slice == root) {
        result.extend_from_slice(&remaining[..index]);
        result.extend_from_slice(b"<repository>");
        remaining = &remaining[index + root.len()..];
    }
    result.extend_from_slice(remaining);
    result
}

fn drop_informative_content(path: &Path, bytes: Vec<u8>) -> Vec<u8> {
    if path == Path::new("rebase-merge/git-rebase-todo") {
        return truncate_before_comment(&bytes);
    }
    if path == Path::new("rebase-merge/patch") {
        return normalise_patch_abbreviations(&bytes);
    }
    bytes
}

fn truncate_before_comment(bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(b"#") {
            break;
        }
        result.extend_from_slice(line);
    }
    result
}

fn normalise_patch_abbreviations(bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(b"index ") {
            result.extend_from_slice(b"index <normalised>\n");
        } else {
            result.extend_from_slice(line);
        }
    }
    result
}

fn snapshot(
    root: &Path,
    repository_root: &Path,
    admin: bool,
) -> BTreeMap<PathBuf, (String, String)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(root.join(&folder)).expect("snapshot directory") {
            let entry = entry.expect("snapshot entry");
            let path = folder.join(entry.file_name());
            if path == Path::new(".git")
                || (admin
                    && [
                        "objects",
                        "index",
                        "hooks",
                        "logs",
                        "worktrees",
                        "packed-refs",
                        "gitvane-checkout.lock",
                        "AUTO_MERGE",
                        "COMMIT_EDITMSG",
                        "rebase-merge/git-rebase-todo.backup",
                    ]
                    .iter()
                    .any(|name| path == Path::new(name)))
                || (admin && path.starts_with("refs/ngg"))
                || (admin && path.starts_with("gitvane/discards"))
            {
                continue;
            }
            let metadata = std::fs::symlink_metadata(entry.path()).expect("snapshot metadata");
            if metadata.is_dir() {
                pending.push(path);
                continue;
            }
            let bytes = if metadata.is_symlink() {
                std::fs::read_link(entry.path())
                    .expect("snapshot link")
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec()
            } else {
                std::fs::read(entry.path()).expect("snapshot file")
            };
            let bytes = if admin { drop_informative_content(&path, bytes) } else { bytes };
            found.insert(
                path,
                (describe_mode(&metadata), shown(&normalise(bytes, repository_root))),
            );
        }
    }
    found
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
    assert_same_entries(
        &worktree_listing(&twin.gitvane_path),
        &worktree_listing(&twin.git_path),
        "working tree files diverged",
    );
}

pub fn assert_state_files_match(twin: &TwinRepos) {
    let ours = snapshot(twin.gitvane.path(), &twin.gitvane_path, true);
    let git = snapshot(twin.git.path(), &twin.git_path, true);
    assert!(!git.is_empty(), "Git admin snapshot must be populated");
    assert_same_entries(&ours, &git, "Git state files diverged");
    let ours_logs = twin.gitvane.path().join("logs");
    let git_logs = twin.git.path().join("logs");
    assert_eq!(ours_logs.exists(), git_logs.exists(), "reflog directory presence");
    if git_logs.exists() {
        let logs = snapshot(&git_logs, &twin.git_path, false);
        assert!(!logs.is_empty(), "Git reflogs must be populated");
        assert_same_entries(
            &snapshot(&ours_logs, &twin.gitvane_path, false),
            &logs,
            "reflog bytes",
        );
    }
}

fn read_state_file(path: &Path, file: &str) -> Option<Vec<u8>> {
    let repo = Repository::open(path).expect("state repository");
    read_optional(&repo.path().join(file))
}

pub fn assert_sequencer_matches(twin: &TwinRepos) {
    for file in ["head", "todo", "abort-safety", "opts"] {
        assert_eq!(
            read_state_file(&twin.gitvane_path, &format!("sequencer/{file}")).as_deref().map(shown),
            read_state_file(&twin.git_path, &format!("sequencer/{file}")).as_deref().map(shown),
            "sequencer file {file} diverged"
        );
    }
}

pub fn assert_commits_match(twin: &TwinRepos, gitvane_oid: Oid, git_oid: Oid) {
    let ours = twin.gitvane.odb().expect("GitVane commit database");
    let git = twin.git.odb().expect("git commit database");
    let actual = ours.read(gitvane_oid).expect("GitVane raw commit");
    let expected = git.read(git_oid).expect("git raw commit");
    assert_eq!(actual.kind(), git2::ObjectType::Commit);
    assert_eq!(expected.kind(), git2::ObjectType::Commit);
    assert_eq!(shown(actual.data()), shown(expected.data()), "raw commit bytes diverged");
}

pub fn assert_identical(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_head_matches(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
    assert_state_files_match(twin);
    assert_linked_worktrees_match(twin);
    assert_raw_objects_match(twin);
}

fn assert_linked_worktrees_match(twin: &TwinRepos) {
    let names = twin.git.worktrees().expect("git worktree names");
    let ours = twin.gitvane.worktrees().expect("GitVane worktree names");
    let names = names.iter().collect::<Result<BTreeSet<_>, _>>().expect("git worktree names");
    let ours = ours.iter().collect::<Result<BTreeSet<_>, _>>().expect("GitVane worktree names");
    assert_eq!(ours, names, "linked worktree registrations");
    for name in names {
        let ours = twin.gitvane.find_worktree(name).expect("GitVane linked worktree");
        let git = twin.git.find_worktree(name).expect("git linked worktree");
        let left = Repository::open(ours.path()).expect("GitVane linked repository");
        let right = Repository::open(git.path()).expect("git linked repository");
        assert_eq!(index_listing(ours.path()), index_listing(git.path()), "linked index");
        assert_eq!(
            left.head().expect("linked HEAD").target(),
            right.head().expect("linked HEAD").target()
        );
        assert_eq!(
            left.find_reference("HEAD").expect("linked HEAD").symbolic_target_bytes(),
            right.find_reference("HEAD").expect("linked HEAD").symbolic_target_bytes(),
            "linked symbolic HEAD"
        );
        assert_eq!(
            snapshot(left.path(), &twin.gitvane_path, true),
            snapshot(right.path(), &twin.git_path, true),
            "linked state files"
        );
        assert_eq!(
            read_optional(&left.path().join("logs").join("HEAD")).as_deref().map(shown),
            read_optional(&right.path().join("logs").join("HEAD")).as_deref().map(shown),
            "linked reflog for {name} diverged"
        );
    }
}

fn assert_raw_objects_match(twin: &TwinRepos) {
    let mut pending = Vec::new();
    for reference in twin.git.references().expect("object roots") {
        let reference =
            reference.expect("object reference").resolve().expect("resolve object root");
        pending.push(reference.target().expect("object root target"));
    }
    pending.push(twin.git.head().expect("object HEAD").target().expect("object HEAD target"));
    for name in twin.git.worktrees().expect("object worktrees").iter() {
        let worktree =
            twin.git.find_worktree(name.expect("object worktree name")).expect("object worktree");
        let repo = Repository::open(worktree.path()).expect("object linked repository");
        pending.push(
            repo.head().expect("object linked HEAD").target().expect("object linked HEAD target"),
        );
    }
    let mut visited = BTreeSet::new();
    let mut population = 0;
    let ours = twin.gitvane.odb().expect("GitVane object database");
    let git = twin.git.odb().expect("git object database");
    while let Some(oid) = pending.pop() {
        if !visited.insert(oid) {
            continue;
        }
        let object = twin.git.find_object(oid, None).expect("reachable object");
        match object.kind() {
            Some(git2::ObjectType::Commit) => {
                pending.extend(object.as_commit().expect("commit").parent_ids());
            }
            Some(git2::ObjectType::Tag) => {
                pending.push(object.as_tag().expect("tag").target_id());
            }
            _ => continue,
        }
        let expected = git.read(oid).expect("git raw object");
        let actual = ours.read(oid).expect("GitVane raw object");
        assert_eq!(actual.kind(), expected.kind(), "object type {oid}");
        assert_eq!(actual.data(), expected.data(), "object bytes {oid}");
        population += 1;
    }
    assert!(population > 0, "raw commit/tag comparison must be populated");
}

pub fn assert_all_cases_succeed(marker_env: &str, cases: &[&str], exact_test_path: &str) {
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

pub fn prepare_merge_repository(path: &Path) {
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "core.logAllRefUpdates", "true"]);
}

pub fn commit_file(path: &Path, name: &str, content: &str, message: &str) {
    fs::write(path.join(name), content).expect("write fixture file");
    real_git(path, &["add", "--", name]);
    real_git(path, &["commit", "-qm", message]);
}

pub fn head_tree_id(path: &Path) -> Oid {
    let repository = Repository::open(path).expect("open repository");
    let head = repository.head().expect("HEAD");
    let commit = head.peel_to_commit().expect("HEAD commit");
    commit.tree().expect("HEAD tree").id()
}
