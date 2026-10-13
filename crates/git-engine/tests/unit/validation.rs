use super::{
    STACK_RESTACK_WORKTREE_DIR_NAME, canonical_git_directories, canonical_oid,
    reject_git_directory_path, validated_path,
};
use git2::{Repository, Signature};
use shared_errors::Error;
use std::fs;
use std::os::unix::fs::symlink;

const REASON: &str = "noncanonical test oid";
const VALID_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const UPPERCASE_OID: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const ZERO_OID: &str = "0000000000000000000000000000000000000000";
const RESTACK_WORKTREE_NAME: &str = "restack-boundary";
const METADATA_ALIAS: &str = "metadata";
const METADATA_CONFIG_PATH: &str = "metadata/config";
const CONFLICT_PATH: &str = "conflicted.txt";
const CONFLICT_CONTENT: &str = "conflict content\n";
const TEST_AUTHOR: &str = "Restack boundary test";
const TEST_EMAIL: &str = "restack@example.invalid";
const INITIAL_COMMIT: &str = "initial";
const WORKTREE_NAME: &str = "shared-directory-collector";

#[test]
fn canonical_oid_accepts_only_full_lowercase_nonzero_oids() {
    assert_eq!(canonical_oid(VALID_OID, REASON).expect("canonical oid").to_string(), VALID_OID);
    let uppercase = canonical_oid(UPPERCASE_OID, REASON).expect_err("uppercase oid");
    assert!(matches!(uppercase, Error::Validation { reason } if reason == REASON));
    let zero = canonical_oid(ZERO_OID, REASON).expect_err("zero oid");
    assert!(matches!(zero, Error::Validation { reason } if reason == REASON));
    let error = canonical_oid("invalid", REASON).expect_err("malformed oid");
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn canonical_git_directory_collector_deduplicates_repository_and_keeps_worktree_dirs() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::init(root.path()).unwrap();
    let signature = Signature::now(TEST_AUTHOR, TEST_EMAIL).unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, INITIAL_COMMIT, &tree, &[]).unwrap();

    let (repository_directories, _) = canonical_git_directories(&repo).unwrap();
    assert_eq!(repository_directories.len(), 1);
    assert_eq!(repository_directories[0], repo.path().canonicalize().unwrap());

    let worktree_path = root.path().join(WORKTREE_NAME);
    let worktree = repo.worktree(WORKTREE_NAME, &worktree_path, None).unwrap();
    let worktree_repo = Repository::open_from_worktree(&worktree).unwrap();
    let (worktree_directories, _) = canonical_git_directories(&worktree_repo).unwrap();
    let collected_directories =
        repository_directories.iter().chain(&worktree_directories).collect::<Vec<_>>();
    assert!(!collected_directories.is_empty());
    assert_eq!(worktree_directories.len(), 2);
    assert_eq!(worktree_directories[0], worktree_repo.path().canonicalize().unwrap());
    assert_eq!(worktree_directories[1], worktree_repo.commondir().canonicalize().unwrap());
    assert_ne!(worktree_directories[0], worktree_directories[1]);
}

#[test]
fn restack_git_directory_boundary_refuses_lexically_valid_metadata_alias() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let signature = Signature::now(TEST_AUTHOR, TEST_EMAIL).unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, INITIAL_COMMIT, &tree, &[]).unwrap();
    let common = repo.commondir().canonicalize().unwrap();
    let restack_root = common.join(STACK_RESTACK_WORKTREE_DIR_NAME);
    fs::create_dir(&restack_root).unwrap();
    let workdir = restack_root.join(RESTACK_WORKTREE_NAME);
    let worktree = repo.worktree(RESTACK_WORKTREE_NAME, &workdir, None).unwrap();
    let restack = Repository::open_from_worktree(&worktree).unwrap();
    assert!(restack.is_worktree());
    assert_eq!(restack.commondir().canonicalize().unwrap(), common);
    assert_eq!(restack.workdir().unwrap().canonicalize().unwrap(), workdir);

    fs::write(workdir.join(CONFLICT_PATH), CONFLICT_CONTENT).unwrap();
    let conflict = workdir.join(validated_path(CONFLICT_PATH).unwrap()).canonicalize().unwrap();
    reject_git_directory_path(&restack, CONFLICT_PATH, &conflict).unwrap();

    symlink(&common, workdir.join(METADATA_ALIAS)).unwrap();
    let relative = validated_path(METADATA_CONFIG_PATH).unwrap();
    let target = workdir.join(relative).canonicalize().unwrap();
    assert_eq!(target, common.join("config").canonicalize().unwrap());
    assert!(target.starts_with(&common));
    assert!(!target.starts_with(&workdir));
    assert!(!target.starts_with(restack.path().canonicalize().unwrap()));
    let config_before = fs::read(&target).unwrap();
    let refused = reject_git_directory_path(&restack, METADATA_CONFIG_PATH, &target).unwrap_err();
    assert!(matches!(
        refused,
        Error::GitDirectoryAccessRefused { path } if path == METADATA_CONFIG_PATH
    ));
    assert_eq!(fs::read(target).unwrap(), config_before);
}
