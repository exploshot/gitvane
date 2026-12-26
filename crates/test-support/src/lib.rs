use std::process::{Command, Output};
use std::sync::Once;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use git2::{ConfigLevel, Index, IndexAddOption, Oid, Repository, Signature, Time, Tree};

mod fake_op;
mod own_process;

pub use fake_op::FakeOp;
pub use own_process::{assert_one_test_ran, sibling_test, test_process, this_test};

const NO_CONFIG_SEARCH_PATH: &str = "";
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const HEAD_REF: &str = "HEAD";
const FIXTURE_AUTHOR_NAME: &str = "merge fixture";
const FIXTURE_AUTHOR_EMAIL: &str = "merge@example.invalid";
const FIXTURE_MESSAGE: &str = "fixture";
const BLOB_FILE_MODE: i32 = 0o100644;
const TREE_FIXTURE_NAME: &str = "Fixture";
const TREE_FIXTURE_EMAIL: &str = "fixture@example.test";
const TREE_FIXTURE_SECONDS: i64 = 1;
const TREE_FIXTURE_OFFSET_MINUTES: i32 = 0;
const NULL_DEVICE: &str = "/dev/null";
const ISOLATED_GIT_CONFIG: [&str; 8] = [
    "-c",
    "user.name=Ada",
    "-c",
    "user.email=ada@example.com",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=/dev/null",
];
pub const TEST_AUTHOR_NAME: &str = "Test Author";
pub const TEST_AUTHOR_EMAIL: &str = "author@example.test";

const SCRATCH_PREFIX: &str = "ngg-git-engine-test";
const INITIAL_SEQUENCE: u64 = 0;
const SEQUENCE_INCREMENT: u64 = 1;
static NEXT_SCRATCH_ID: AtomicU64 = AtomicU64::new(INITIAL_SEQUENCE);

static ISOLATE_CONFIG: Once = Once::new();

pub fn isolate_ambient_git_config() {
    ISOLATE_CONFIG.call_once(|| {
        for level in [ConfigLevel::System, ConfigLevel::Global, ConfigLevel::XDG] {
            unsafe {
                git2::opts::set_search_path(level, NO_CONFIG_SEARCH_PATH).unwrap();
            }
        }
    });
}

pub fn scratch_repo_path(name: &str) -> PathBuf {
    assert_eq!(Path::new(name).file_name(), Some(OsStr::new(name)));
    let sequence = NEXT_SCRATCH_ID.fetch_add(SEQUENCE_INCREMENT, Ordering::Relaxed);
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().canonicalize().unwrap();
    root.join(format!("{SCRATCH_PREFIX}-{name}-{}-{timestamp}-{sequence}", process::id()))
}

pub struct ScratchRepo {
    pub repo: Repository,
    pub path: PathBuf,
}

impl ScratchRepo {
    pub fn path(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

impl Drop for ScratchRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn init_repo(name: &str) -> ScratchRepo {
    let path = scratch_repo_path(name);
    std::fs::create_dir_all(&path).unwrap();
    let repo = Repository::init(&path).unwrap();
    ScratchRepo { repo, path }
}

pub fn repository() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    (directory, repository)
}

pub fn write_file(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let target = root.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(target, body).unwrap();
}

pub fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

pub fn stage_all(repo: &Repository) -> Index {
    let mut index = repo.index().unwrap();
    index.add_all(["*"], IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    index
}

pub fn write_and_stage(repo: &Repository, path: &str, content: impl AsRef<[u8]>) {
    write_file(repo.workdir().unwrap(), path, content);
    stage(repo, path);
}

pub fn signature(name: &str, email: &str) -> Signature<'static> {
    Signature::now(name, email).unwrap()
}

pub fn configure_identity(repo: &Repository, name: &str, email: &str) {
    let mut config = repo.config().unwrap();
    config.set_str(USER_NAME_KEY, name).unwrap();
    config.set_str(USER_EMAIL_KEY, email).unwrap();
}

pub fn configure_upper_filter(repo: &Repository, pattern: &str) {
    let info = repo.path().join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), format!("{pattern} filter=upper\n")).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("filter.upper.smudge", "tr a-z A-Z").unwrap();
    config.set_str("filter.upper.clean", "tr A-Z a-z").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
}

pub fn break_upper_filter(repo: &Repository) {
    repo.config().unwrap().set_str("filter.upper.smudge", "false").unwrap();
}

pub fn commit_file_at(repo: &Repository, path: &str, content: &str) {
    let workdir = repo.workdir().unwrap();
    std::fs::write(workdir.join(path), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = signature(FIXTURE_AUTHOR_NAME, FIXTURE_AUTHOR_EMAIL);
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repo.commit(Some(HEAD_REF), &signature, &signature, FIXTURE_MESSAGE, &tree, &parent_refs)
        .unwrap();
}

pub fn test_signature() -> Signature<'static> {
    signature(TEST_AUTHOR_NAME, TEST_AUTHOR_EMAIL)
}

pub fn commit_all(repo: &Repository, message: &str, parent: Option<Oid>) -> Oid {
    let signature = test_signature();
    let parents: Vec<_> = parent.into_iter().collect();
    commit_staged_to(repo, Some(HEAD_REF), &parents, message, &signature)
}

pub fn commit_staged_to(
    repo: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    message: &str,
    signature: &Signature<'_>,
) -> Oid {
    let mut index = repo.index().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parents: Vec<_> = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect();
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(reference, signature, signature, message, &tree, &parents).unwrap()
}

pub fn commit_blobs(
    repo: &Repository,
    reference: Option<&str>,
    parent: Option<Oid>,
    files: &[(&str, &str)],
    message: &str,
) -> Oid {
    let time = Time::new(TREE_FIXTURE_SECONDS, TREE_FIXTURE_OFFSET_MINUTES);
    let signature = Signature::new(TREE_FIXTURE_NAME, TREE_FIXTURE_EMAIL, &time).unwrap();
    let parents: Vec<_> = parent.into_iter().collect();
    commit_blob_tree(repo, reference, &parents, files, message, &signature)
}

pub fn commit_blob_tree(
    repo: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    files: &[(&str, &str)],
    message: &str,
    signature: &Signature<'_>,
) -> Oid {
    let tree = blob_tree(repo, None, files);
    let parents: Vec<_> = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect();
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(reference, signature, signature, message, &tree, &parents).unwrap()
}

pub fn commit_child_tree(
    repo: &Repository,
    reference: Option<&str>,
    parent: Oid,
    files: &[(&str, &str)],
    message: &str,
    signature: &Signature<'_>,
) -> Oid {
    let parent = repo.find_commit(parent).unwrap();
    let tree = blob_tree(repo, Some(&parent.tree().unwrap()), files);
    repo.commit(reference, signature, signature, message, &tree, &[&parent]).unwrap()
}

fn blob_tree<'repo>(
    repo: &'repo Repository,
    base: Option<&Tree<'_>>,
    files: &[(&str, &str)],
) -> Tree<'repo> {
    let mut builder = repo.treebuilder(base).unwrap();
    for (name, content) in files {
        let blob = repo.blob(content.as_bytes()).unwrap();
        builder.insert(name, blob, BLOB_FILE_MODE).unwrap();
    }
    repo.find_tree(builder.write().unwrap()).unwrap()
}

pub fn write_files(root: &Path, files: &[(impl AsRef<str>, impl AsRef<[u8]>)]) {
    for (relative, body) in files {
        write_file(root, relative.as_ref(), body);
    }
}

pub fn commit_index(repo: &Repository, message: &str, signature: &Signature<'_>) -> Oid {
    let mut index = repo.index().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repo.commit(Some(HEAD_REF), signature, signature, message, &tree, &parent_refs).unwrap()
}

pub fn commit_path(
    repo: &Repository,
    path: &str,
    content: impl AsRef<[u8]>,
    message: &str,
    signature: &Signature<'_>,
) -> Oid {
    write_and_stage(repo, path, content);
    commit_index(repo, message, signature)
}

pub fn commit_files(
    repo: &Repository,
    files: &[(&str, &str)],
    signature: &Signature<'_>,
) -> String {
    write_files(repo.workdir().unwrap(), files);
    for (path, _) in files {
        stage(repo, path);
    }
    commit_index(repo, FIXTURE_MESSAGE, signature).to_string()
}

pub fn commit_worktree(repo: &Repository, message: &str) -> String {
    stage_all(repo);
    let signature = signature(TREE_FIXTURE_NAME, TREE_FIXTURE_EMAIL);
    commit_index(repo, message, &signature).to_string()
}

pub fn git_command(path: impl AsRef<Path>) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(path.as_ref());
    command
}

pub fn git_output(path: &Path, args: &[&str]) -> Output {
    git_command(path).args(args).output().unwrap()
}

pub fn isolated_git_command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .args(ISOLATED_GIT_CONFIG)
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory);
    command
}

pub fn git(path: &Path, args: &[&str]) -> String {
    let output = git_output(path, args);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[macro_export]
macro_rules! recover_nothing {
    () => {
        fn recover_lost(
            &self,
            _run_id: shared_types::agent_runtime::AgentRunId,
            _attempt: shared_types::agent_runtime::RunAttempt,
            _fence: agents::RepositoryLeaseFence,
        ) -> agents::AgentRunFuture<Option<agents::RunnerStopProof>> {
            Box::pin(async { Ok(None) })
        }
    };
}

pub fn shallow_merge_clone() -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    for (key, value) in
        [("user.name", "Test"), ("user.email", "test@example.test"), ("commit.gpgsign", "false")]
    {
        git(&source, &["config", key, value]);
    }
    let commit = |subject: &str| git(&source, &["commit", "-q", "--allow-empty", "-m", subject]);
    commit("A");
    commit("B");
    git(&source, &["switch", "-qc", "feature"]);
    commit("F1");
    git(&source, &["switch", "-q", "main"]);
    commit("C");
    git(&source, &["switch", "-q", "feature"]);
    git(&source, &["merge", "-q", "--no-ff", "-m", "M", "main"]);
    git(&source, &["switch", "-q", "main"]);
    let url = format!("file://{}", source.display());
    let checkout = root.path().join("shallow");
    let target = checkout.to_str().unwrap();
    git(root.path(), &["clone", "-q", "--depth=2", "--no-single-branch", &url, target]);
    assert_eq!(git(&checkout, &["rev-parse", "--is-shallow-repository"]), "true");
    (root, checkout)
}
