pub mod bare_remote;
#[cfg(unix)]
pub mod script_fixture;
#[cfg(unix)]
pub mod terminal_sync;

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use git2::{Oid, Repository};
pub use test_support::{commit_all, test_signature, write_file};

const SCRATCH_PREFIX: &str = "ngg-git-engine-test";
const INITIAL_SEQUENCE: u64 = 0;
const SEQUENCE_INCREMENT: u64 = 1;
#[cfg(target_os = "macos")]
const SCRATCH_ROOT: &str = "/Volumes/data/claude-scratch";
const BLOB_FILE_MODE: i32 = 0o100644;
static NEXT_SCRATCH_ID: AtomicU64 = AtomicU64::new(INITIAL_SEQUENCE);

pub fn enum_variant_count(source: &str, name: &str) -> usize {
    let parsed = syn::parse_file(source).expect("valid source");
    let found = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .expect("the enum exists");
    let count = found.variants.len();
    assert!(count > 0, "empty enum {name}");
    count
}

pub fn scratch_repo_path(name: &str) -> PathBuf {
    assert_eq!(Path::new(name).file_name(), Some(OsStr::new(name)));
    let sequence = NEXT_SCRATCH_ID.fetch_add(SEQUENCE_INCREMENT, Ordering::Relaxed);
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    #[cfg(target_os = "macos")]
    let root = PathBuf::from(SCRATCH_ROOT);
    #[cfg(not(target_os = "macos"))]
    let root = std::env::temp_dir();
    root.join(format!("{SCRATCH_PREFIX}-{name}-{}-{timestamp}-{sequence}", process::id()))
}

const STRUCTURAL_HELPER_EXECUTABLE: &str = env!("CARGO_BIN_EXE_gitvane-structural-helper");

pub fn configure_real_structural_helper() {
    let helper = PathBuf::from(STRUCTURAL_HELPER_EXECUTABLE);
    let _ = git_engine::structural_helper::configure_helper_executable(helper);
}

pub fn install_pre_push_hook(repo: &Repository, script: &str) -> PathBuf {
    let hooks = repo.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-push");
    #[cfg(unix)]
    script_fixture::write_executable(&hook, script);
    #[cfg(not(unix))]
    std::fs::write(&hook, script).unwrap();
    repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    hook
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

pub fn commit_with_files(
    repo: &Repository,
    parent: Oid,
    message: &str,
    files: &[(&str, &str)],
) -> Oid {
    test_support::commit_child_tree(repo, None, parent, files, message, &test_signature())
}

pub fn commit_file(
    repo: &Repository,
    parent: Oid,
    path: &str,
    content: &str,
    message: &str,
) -> Oid {
    commit_with_files(repo, parent, message, &[(path, content)])
}

pub fn local_pull_request_signature() -> git2::Signature<'static> {
    git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(1, 0)).unwrap()
}

pub fn commit_labeled_tree(repo: &Repository, parents: &[Oid], label: &str) -> Oid {
    let parent_commits: Vec<_> =
        parents.iter().map(|parent| repo.find_commit(*parent).unwrap()).collect();
    let base_tree = parent_commits.first().map(|parent| parent.tree().unwrap());
    let blob = repo.blob(label.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(base_tree.as_ref()).unwrap();
    builder.insert(format!("{}.txt", label.replace('/', "-")), blob, BLOB_FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let parent_refs: Vec<_> = parent_commits.iter().collect();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, label, &tree, &parent_refs).unwrap()
}

pub fn set_branch(repo: &Repository, name: &str, tip: Oid) {
    let commit = repo.find_commit(tip).unwrap();
    repo.branch(name, &commit, true).unwrap();
}

pub fn checkout_branch(scratch: &ScratchRepo, branch_name: &str) {
    scratch.repo.set_head(&format!("refs/heads/{branch_name}")).unwrap();
    scratch.repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
}

pub fn add_worktree(repo_path: &str, name: &str, branch: &str) -> shared_types::WorktreeState {
    git_engine::add_worktree(
        repo_path,
        name,
        name,
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
}

pub fn init_checked_out_repo(
    name: &str,
    branch: &str,
    files: &[(&str, &str)],
) -> (ScratchRepo, Oid) {
    let scratch = init_repo(name);
    let root =
        test_support::commit_blob_tree(&scratch.repo, None, &[], files, "root", &test_signature());
    set_branch(&scratch.repo, branch, root);
    checkout_branch(&scratch, branch);
    (scratch, root)
}
