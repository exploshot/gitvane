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

use git2::{Oid, Repository, Signature};

const HEAD_REF: &str = "HEAD";
const TEST_AUTHOR: &str = "Test Author";
const TEST_EMAIL: &str = "author@example.test";
const SCRATCH_PREFIX: &str = "ngg-git-engine-test";
const INITIAL_SEQUENCE: u64 = 0;
const SEQUENCE_INCREMENT: u64 = 1;
#[cfg(target_os = "macos")]
const SCRATCH_ROOT: &str = "/Volumes/data/claude-scratch";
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

pub fn test_signature() -> Signature<'static> {
    Signature::now(TEST_AUTHOR, TEST_EMAIL).unwrap()
}

pub fn write_file(repo_path: &Path, relative: &str, content: &str) {
    let target = repo_path.join(relative);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, content).unwrap();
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

pub fn commit_all(repo: &Repository, message: &str, parent: Option<Oid>) -> Oid {
    let mut index = repo.index().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = test_signature();
    let parent_commit = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parent_refs: Vec<&git2::Commit<'_>> = parent_commit.iter().collect();
    repo.commit(Some(HEAD_REF), &signature, &signature, message, &tree, &parent_refs).unwrap()
}
