use crate::common;

use std::path::Path;
use test_support::{TEST_AUTHOR_EMAIL, TEST_AUTHOR_NAME, signature};

use git2::{Repository, WorktreeAddOptions};

use common::bare_remote::{BareRemoteFixture, MAIN_REF, TRACKED_FILE};
use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use shared_errors::{Error, Result};
use shared_types::{PullPolicy, PullRequest};

const FEATURE_BRANCH: &str = "feature";
const FEATURE_WORKTREE_NAME: &str = "feature-worktree";
const MAIN_ROOT_COUNT: usize = 2;

fn init_repo(root: &Path) -> Repository {
    std::fs::create_dir_all(root).expect("scratch dir must be creatable");
    let repo = Repository::init(root).expect("repository must be initializable");
    std::fs::write(root.join("README.md"), "fixture\n").expect("fixture file must be writable");
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new("README.md")).expect("fixture file must be stageable");
    index.write().expect("index must be writable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    {
        let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
        repo.commit(
            Some("HEAD"),
            &signature(TEST_AUTHOR_NAME, TEST_AUTHOR_EMAIL),
            &signature(TEST_AUTHOR_NAME, TEST_AUTHOR_EMAIL),
            "initial commit",
            &tree,
            &[],
        )
        .expect("initial commit must succeed");
    }
    repo
}

#[test]
fn main_worktree_alone_yields_exactly_its_recovery_and_sequencer_roots() {
    let scratch = tempfile::tempdir().expect("tempdir must be creatable");
    let repo = init_repo(scratch.path());
    let repo_path = scratch.path().to_str().expect("scratch path must be UTF-8");

    let active_worktrees: Vec<_> = git_engine::list_worktrees(repo_path)
        .expect("worktrees must list")
        .into_iter()
        .filter(|worktree| !worktree.prunable)
        .collect();
    assert!(!active_worktrees.is_empty(), "fixture must have at least one active worktree");
    assert_eq!(active_worktrees.len(), 1, "fixture has only the main worktree");

    let roots = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert_eq!(
        roots.len(),
        active_worktrees.len() * MAIN_ROOT_COUNT,
        "main worktree with no linked worktrees"
    );
    let git_dir = repo.path().canonicalize().expect("gitdir must be canonicalizable");
    for root in &roots {
        assert!(root.is_absolute(), "{root:?} must be absolute");
        assert_eq!(
            root.parent(),
            Some(git_dir.as_path()),
            "{root:?} must be a direct gitdir child"
        );
        assert!(!root.exists(), "recovery roots must not need to exist yet");
    }
}

#[test]
fn an_ordinary_repository_subdirectory_is_not_mistaken_for_a_linked_worktree() {
    let scratch = tempfile::tempdir().expect("tempdir must be creatable");
    init_repo(scratch.path());
    let repo_path = scratch.path().to_str().expect("scratch path must be UTF-8");
    let before = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert!(!before.is_empty(), "a fresh repository must already expose recovery roots");
    assert_eq!(before.len(), MAIN_ROOT_COUNT);

    let plain_dir = scratch.path().join("not-a-worktree");
    std::fs::create_dir_all(&plain_dir).expect("plain directory must be creatable");

    let active_worktrees = git_engine::list_worktrees(repo_path).expect("worktrees must list");
    let active_worktrees: Vec<_> =
        active_worktrees.into_iter().filter(|worktree| !worktree.prunable).collect();
    assert_eq!(active_worktrees.len(), 1, "an ordinary directory must not register as a worktree");

    let after = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert_eq!(after, before, "an ordinary subdirectory must not mint new recovery roots");
}

#[test]
fn main_and_linked_worktree_each_contribute_their_own_absolute_roots() {
    let scratch = tempfile::tempdir().expect("tempdir must be creatable");
    let repo = init_repo(scratch.path());
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let branch = repo.branch(FEATURE_BRANCH, &head, false).unwrap();
    let linked_path = scratch.path().join(FEATURE_WORKTREE_NAME);
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree(FEATURE_WORKTREE_NAME, &linked_path, Some(&options))
        .expect("linked worktree must be creatable");

    let repo_path = scratch.path().to_str().expect("scratch path must be UTF-8");

    let active_worktrees: Vec<_> = git_engine::list_worktrees(repo_path)
        .expect("worktrees must list")
        .into_iter()
        .filter(|worktree| !worktree.prunable)
        .collect();
    assert!(!active_worktrees.is_empty(), "fixture must have at least one active worktree");
    assert_eq!(active_worktrees.len(), 2, "main plus one linked active worktree");

    let roots = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert_eq!(
        roots.len(),
        active_worktrees.len() * MAIN_ROOT_COUNT,
        "main plus one linked worktree"
    );

    let main_git_dir = repo.path().canonicalize().expect("main gitdir must be canonicalizable");
    let linked_repo = Repository::open(&linked_path).expect("linked worktree must be openable");
    let linked_git_dir =
        linked_repo.path().canonicalize().expect("linked gitdir must be canonicalizable");
    assert_ne!(main_git_dir, linked_git_dir, "each worktree owns a distinct gitdir");

    let under_main =
        roots.iter().filter(|root| root.parent() == Some(main_git_dir.as_path())).count();
    let under_linked =
        roots.iter().filter(|root| root.parent() == Some(linked_git_dir.as_path())).count();
    assert_eq!(under_main, MAIN_ROOT_COUNT, "main worktree recovery/sequencer root count");
    assert_eq!(under_linked, MAIN_ROOT_COUNT, "linked worktree recovery/sequencer root count");
    for root in &roots {
        assert!(root.is_absolute(), "{root:?} must be absolute");
    }
}

#[test]
fn main_and_linked_worktree_entrypoints_share_one_canonical_recovery_ref_root() {
    let scratch = tempfile::tempdir().expect("tempdir must be creatable");
    let repo = init_repo(scratch.path());
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let branch = repo.branch(FEATURE_BRANCH, &head, false).unwrap();
    let linked_path = scratch.path().join(FEATURE_WORKTREE_NAME);
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree(FEATURE_WORKTREE_NAME, &linked_path, Some(&options))
        .expect("linked worktree must be creatable");

    let repo_path = scratch.path().to_str().expect("scratch path must be UTF-8");
    let linked_path_str = linked_path.to_str().expect("linked path must be UTF-8");

    let active_worktrees: Vec<_> = git_engine::list_worktrees(repo_path)
        .expect("worktrees must list")
        .into_iter()
        .filter(|worktree| !worktree.prunable)
        .collect();
    assert!(!active_worktrees.is_empty(), "fixture must have at least one active worktree");
    assert_eq!(active_worktrees.len(), 2, "main plus one linked active worktree");

    let root_from_main = git_engine::repository_recovery_ref_watch_root(repo_path).unwrap();
    let root_from_linked = git_engine::repository_recovery_ref_watch_root(linked_path_str).unwrap();
    assert_eq!(
        root_from_main, root_from_linked,
        "main and linked entrypoints must resolve to one common-gitdir ref watch root"
    );
    assert!(root_from_main.is_absolute(), "{root_from_main:?} must be absolute");
    assert!(!root_from_main.exists(), "the ref watch root must not need to exist yet");

    let common = repo.path().canonicalize().expect("common gitdir must be canonicalizable");
    assert_ne!(root_from_main, common, "the ref root must not collapse onto the gitdir itself");
    let ancestor = root_from_main.parent().expect("the ref root must have a parent");
    assert_ne!(
        ancestor, common,
        "the ref root's parent must be a distinct descendant of the gitdir"
    );
    assert!(
        ancestor.starts_with(&common),
        "the ref root's parent must live under the common gitdir, got {ancestor:?}"
    );
    let grandparent = ancestor.parent().expect("the ref root's parent must itself have a parent");
    assert_ne!(
        grandparent, common,
        "the ref root's grandparent must also be distinct from the gitdir"
    );
    assert!(
        grandparent.starts_with(&common),
        "the ref root's grandparent must live under the common gitdir, got {grandparent:?}"
    );
}

#[test]
fn a_stray_directory_under_git_worktrees_is_not_trusted_as_a_registered_worktree() {
    let scratch = tempfile::tempdir().expect("tempdir must be creatable");
    let repo = init_repo(scratch.path());
    let repo_path = scratch.path().to_str().expect("scratch path must be UTF-8");
    let before = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert!(!before.is_empty(), "a fresh repository must already expose recovery roots");
    assert_eq!(before.len(), MAIN_ROOT_COUNT);

    let git_dir = repo.path().canonicalize().expect("gitdir must be canonicalizable");
    let stray = git_dir.join("worktrees").join("not-a-real-worktree");
    std::fs::create_dir_all(&stray).expect("stray directory must be creatable");

    let unavailable = git_engine::list_worktrees(repo_path).expect("worktrees must list");
    assert!(unavailable.iter().any(|worktree| {
        Path::new(&worktree.path).canonicalize().is_ok_and(|path| path == stray)
            && worktree.unavailable_reason
                == Some(shared_types::WorktreeUnavailableReason::InvalidRepository)
    }));
    let after = git_engine::repository_recovery_watch_roots(repo_path)
        .expect("unavailable worktree is skipped");
    assert_eq!(after, before, "an unregistered directory must not mint roots");
    assert!(!after.iter().any(|root| root.starts_with(&stray)));
    git_engine::repository_watch_relevance(repo_path).expect("unavailable worktree is skipped");
    git_engine::repository_watch_paths(repo_path).expect("unavailable worktree is skipped");
}

#[derive(Default)]
struct RefusingCredentials;
impl CredentialSource for RefusingCredentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential { host: request.remote().host().into(), username: None })
    }
}

const EXPECTED_RECOVERY_ROOT_COUNT: usize = 2;
const SENTINEL_FILE: &str = "sentinel.txt";
const SENTINEL_CONTENT: &str = "external sentinel\n";

fn symlink_root_refuses_fast_forward(fixture_name: &str, root_index: usize) {
    let fixture = BareRemoteFixture::new(fixture_name);
    let repo_path = fixture.local.workdir().unwrap().to_str().unwrap();

    let roots = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert_eq!(roots.len(), EXPECTED_RECOVERY_ROOT_COUNT, "one recovery and one sequencer root");
    for root in &roots {
        assert!(!root.exists(), "recovery roots must not exist before the first fast-forward");
    }

    let head_before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let content_before =
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();
    let index_before = {
        let mut index = fixture.local.index().unwrap();
        index.write_tree().unwrap()
    };

    fixture.advance_remote();

    let external = tempfile::tempdir().unwrap();
    std::fs::write(external.path().join(SENTINEL_FILE), SENTINEL_CONTENT).unwrap();
    std::os::unix::fs::symlink(external.path(), &roots[root_index]).unwrap();

    let external_entries_before: Vec<_> = std::fs::read_dir(external.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(external_entries_before.len(), 1, "external dir must hold only the sentinel");

    let outcome = git_engine::pull_branch(
        repo_path,
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &RefusingCredentials,
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    match outcome {
        Err(Error::Rebase { .. }) => {}
        other => panic!("expected a typed rebase refusal for a symlinked root, got {other:?}"),
    }

    assert_eq!(
        fixture.local.refname_to_id(MAIN_REF).unwrap(),
        head_before,
        "HEAD must be unchanged after a refused fast-forward"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        content_before,
        "the working file must be unchanged after a refused fast-forward"
    );
    let index_after = {
        let mut index = fixture.local.index().unwrap();
        index.write_tree().unwrap()
    };
    assert_eq!(
        index_after, index_before,
        "the index must be unchanged after a refused fast-forward"
    );

    assert_eq!(
        std::fs::read_to_string(external.path().join(SENTINEL_FILE)).unwrap(),
        SENTINEL_CONTENT,
        "the external symlink target must be untouched"
    );

    let roots_after = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert_eq!(
        roots_after.len(),
        EXPECTED_RECOVERY_ROOT_COUNT,
        "the recovery/sequencer root population must be unchanged"
    );
    assert_eq!(roots_after, roots, "the recovery/sequencer root paths must be unchanged");

    let external_entries_after: Vec<_> = std::fs::read_dir(external.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        external_entries_after, external_entries_before,
        "the refused pull must not create extra files via the symlink"
    );
}

#[test]
fn a_symlinked_recovery_root_refuses_a_fast_forward_pull() {
    symlink_root_refuses_fast_forward("symlink-recovery-root", 0);
}

#[test]
fn a_symlinked_sequencer_root_refuses_a_fast_forward_pull() {
    symlink_root_refuses_fast_forward("symlink-sequencer-root", 1);
}
