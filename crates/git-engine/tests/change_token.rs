use std::path::Path;

use git2::{Repository, Signature, WorktreeAddOptions};
use shared_types::{BranchWorktreeCleanliness, WorktreeUnavailableReason};

// see NGG-172
const TRACKED: &str = "tracked.txt";
const TRACKED_IGNORED: &str = "target/retained.txt";
const INITIAL: &[u8] = b"base\n";
const LINKED_WORKTREE_NAME: &str = "linked";
#[cfg(unix)]
const LOCK_REASON: &str = "agent session";
#[cfg(unix)]
const GITLINK_FILE: &str = ".git";
const EXPECTED_MAIN_AND_LINKED_WORKTREES: usize = 2;
#[cfg(unix)]
const READABLE_DIRECTORY_MODE: u32 = 0o755;
#[cfg(unix)]
const READABLE_FILE_MODE: u32 = 0o644;
#[cfg(unix)]
const UNREADABLE_FILE_MODE: u32 = 0o000;

struct Fixture {
    directory: tempfile::TempDir,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::init(directory.path()).unwrap();
        let fixture = Self { directory, repo };
        fixture.write(".gitignore", b"/target/\n/node_modules/\n/worktrees/\n*.cache\n");
        fixture.write(TRACKED, INITIAL);
        fixture.write(TRACKED_IGNORED, INITIAL);
        fixture.stage(".gitignore");
        fixture.stage(TRACKED);
        fixture.stage(TRACKED_IGNORED);
        fixture.commit("initial");
        assert_eq!(fixture.repo.index().unwrap().len(), 3, "tracked fixture population");
        fixture
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn write(&self, relative: &str, content: &[u8]) {
        let path = self.directory.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn stage(&self, relative: &str) {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(relative)).unwrap();
        index.write().unwrap();
    }

    fn commit(&self, message: &str) -> git2::Oid {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = self.repo.find_tree(tree_id).unwrap();
        let signature = Signature::now("Change token", "token@example.test").unwrap();
        let parents = match self.repo.head() {
            Ok(head) => vec![head.peel_to_commit().unwrap()],
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => Vec::new(),
            Err(error) => panic!("unexpected HEAD error: {error}"),
        };
        let parents: Vec<_> = parents.iter().collect();
        self.repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
    }

    fn token(&self) -> String {
        let token = git_engine::get_repository_change_token(self.path()).unwrap();
        assert_eq!(token.len(), 40, "opaque token byte count");
        assert!(token.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        token
    }
}

#[test]
fn head_moves_and_commits_invalidate_the_token() {
    let fixture = Fixture::new();
    let original_head = fixture.repo.head().unwrap().name().unwrap().to_string();
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch("alternate", &commit, false).unwrap();
    let before_checkout = fixture.token();

    fixture.repo.set_head("refs/heads/alternate").unwrap();
    let switched = fixture.token();
    assert_ne!(switched, before_checkout, "HEAD now names a different branch");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(commit.id()), "same commit checkout");

    fixture.repo.set_head(&original_head).unwrap();
    let restored = fixture.token();
    assert_ne!(restored, switched, "HEAD returned to its original branch");
    assert_eq!(fixture.repo.head().unwrap().name().unwrap(), original_head.as_str());

    fixture.write(TRACKED, b"committed change\n");
    fixture.stage(TRACKED);
    let staged = fixture.token();
    let head_before = fixture.repo.head().unwrap().target().unwrap();
    let head_after = fixture.commit("external commit");
    assert_ne!(head_before, head_after, "commit population");
    assert_ne!(fixture.token(), staged, "the commit moved HEAD");
}

#[test]
fn index_writes_invalidate_the_token() {
    let fixture = Fixture::new();
    let before = fixture.token();
    fixture.write(TRACKED, b"staged change\n");
    assert_eq!(fixture.token(), before, "the edit alone is outside the bounded token");

    fixture.stage(TRACKED);
    let staged = fixture.token();
    assert_ne!(staged, before, "the index was rewritten");
    assert_eq!(fixture.repo.index().unwrap().len(), 3, "index population after staging");

    git_engine::unstage_file(fixture.path(), TRACKED).unwrap();
    assert_ne!(fixture.token(), staged, "unstaging rewrote the index");
}

#[test]
fn packed_reference_updates_invalidate_the_token() {
    let fixture = Fixture::new();
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let before = fixture.token();

    fixture.repo.branch("topic", &commit, false).unwrap();
    fixture.repo.refdb().unwrap().compress().unwrap();
    assert!(fixture.repo.commondir().join("packed-refs").is_file());
    let created = fixture.token();
    assert_ne!(created, before, "packing the new branch created reference metadata");
    let branches = git_engine::list_branches_with_checkpoint(fixture.path(), &|| Ok(())).unwrap();
    assert_eq!(branches.len(), 2, "branch population after creation");

    fixture.repo.find_branch("topic", git2::BranchType::Local).unwrap().delete().unwrap();
    assert_ne!(fixture.token(), created, "deleting the packed branch rewrote reference metadata");
}

#[test]
fn in_progress_operation_state_invalidates_the_token() {
    let fixture = Fixture::new();
    let oid = fixture.repo.head().unwrap().target().unwrap().to_string();
    let merge_head = fixture.repo.path().join("MERGE_HEAD");
    let before = fixture.token();

    std::fs::write(&merge_head, format!("{oid}\n")).unwrap();
    let merging = fixture.token();
    assert_ne!(merging, before, "an in-progress merge is visible in the token");

    std::fs::remove_file(&merge_head).unwrap();
    assert_eq!(fixture.token(), before, "clearing the merge state restores the token");
}

#[cfg(unix)]
#[test]
fn locked_permission_denied_worktree_retains_admin_lock_and_allows_registration_removal() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.repo.branch(LINKED_WORKTREE_NAME, &head, false).unwrap();
    let parent = fixture.directory.path().join("blocked");
    std::fs::create_dir(&parent).unwrap();
    let path = parent.join(LINKED_WORKTREE_NAME);
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let worktree = fixture.repo.worktree(LINKED_WORKTREE_NAME, &path, Some(&options)).unwrap();
    worktree.lock(Some(LOCK_REASON)).unwrap();
    let admin_lock =
        fixture.repo.path().join("worktrees").join(LINKED_WORKTREE_NAME).join("locked");
    assert_eq!(std::fs::read_to_string(&admin_lock).unwrap().trim(), LOCK_REASON);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();

    assert!(!worktree.is_prunable(None).unwrap());
    let records = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(records.len(), EXPECTED_MAIN_AND_LINKED_WORKTREES);
    let denied = records.iter().find(|record| record.path == path.to_str().unwrap()).unwrap();
    assert_eq!(denied.unavailable_reason, Some(WorktreeUnavailableReason::PermissionDenied));
    assert!(denied.locked);
    assert_eq!(denied.lock_reason.as_deref(), Some(LOCK_REASON));
    assert!(!denied.prunable);
    let state = git_engine::get_worktree_state(fixture.path(), &denied.path).unwrap();
    assert_eq!(
        state.worktree.unavailable_reason,
        Some(WorktreeUnavailableReason::PermissionDenied)
    );
    fixture.token();
    let base_ref = fixture.repo.head().unwrap().name().unwrap().to_owned();
    git_engine::classify_local_branch(
        fixture.path(),
        &base_ref,
        LINKED_WORKTREE_NAME,
        git_engine::BranchHygieneLimits::standard(),
    )
    .unwrap();
    let report = crate::branch_hygiene::classify_local_branches(
        fixture.path(),
        &base_ref,
        git_engine::BranchHygieneLimits::standard(),
    )
    .unwrap();
    assert_eq!(report.entries.len(), 1);
    let entry =
        report.entries.iter().find(|entry| entry.branch_name == LINKED_WORKTREE_NAME).unwrap();
    let binding = entry.worktree.as_ref().unwrap();
    assert_eq!(binding.cleanliness, BranchWorktreeCleanliness::Unavailable);
    assert!(!binding.prunable);
    assert!(binding.unavailable_reason.as_deref().is_some_and(|reason| !reason.is_empty()));
    let watch = git_engine::repository_watch_relevance(fixture.path()).unwrap();
    assert!(watch.affects_repository(&[]).unwrap());
    assert!(!git_engine::repository_recovery_watch_roots(fixture.path()).unwrap().is_empty());
    assert!(!git_engine::get_commit_graph(fixture.path()).unwrap().is_empty());

    git_engine::set_worktree_lock(
        fixture.path(),
        &shared_types::WorktreeLockRequest {
            worktree_path: denied.path.clone(),
            locked: false,
            reason: None,
        },
    )
    .unwrap();
    let unlocked = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(unlocked.len(), EXPECTED_MAIN_AND_LINKED_WORKTREES);
    let denied = unlocked.iter().find(|record| record.path == path.to_str().unwrap()).unwrap();
    assert!(!denied.locked);
    assert!(!denied.prunable);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(READABLE_DIRECTORY_MODE))
        .unwrap();
    let refusal = git_engine::remove_worktree_registration(fixture.path(), &denied.path);
    assert!(refusal.is_err(), "restored checkout must reject registration removal");
    assert!(path.is_dir());
    assert!(fixture.repo.path().join("worktrees").join(LINKED_WORKTREE_NAME).is_dir());
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();
    let removed = git_engine::remove_worktree_registration(fixture.path(), &denied.path).unwrap();
    assert_eq!(
        removed.worktree.unavailable_reason,
        Some(WorktreeUnavailableReason::PermissionDenied)
    );
    assert_eq!(git_engine::list_worktrees(fixture.path()).unwrap().len(), 1);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(READABLE_DIRECTORY_MODE))
        .unwrap();
    assert!(path.is_dir());
}

#[cfg(unix)]
#[test]
fn registration_removal_preserves_accessible_checkout_with_unreadable_gitlink() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.repo.branch(LINKED_WORKTREE_NAME, &head, false).unwrap();
    let checkout_root = tempfile::tempdir().unwrap();
    let checkout = checkout_root.path().join(LINKED_WORKTREE_NAME);
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree(LINKED_WORKTREE_NAME, &checkout, Some(&options)).unwrap();
    let gitlink = checkout.join(GITLINK_FILE);
    std::fs::set_permissions(&gitlink, std::fs::Permissions::from_mode(UNREADABLE_FILE_MODE))
        .unwrap();

    let records = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(records.len(), EXPECTED_MAIN_AND_LINKED_WORKTREES);
    let denied = records.iter().find(|record| record.path == checkout.to_str().unwrap()).unwrap();
    assert_eq!(denied.unavailable_reason, Some(WorktreeUnavailableReason::PermissionDenied));
    assert!(std::fs::read_dir(&checkout).is_ok());

    let refusal = git_engine::remove_worktree_registration(fixture.path(), &denied.path);
    assert!(refusal.is_err());
    assert!(checkout.is_dir());
    assert!(fixture.repo.path().join("worktrees").join(LINKED_WORKTREE_NAME).is_dir());
    std::fs::set_permissions(&gitlink, std::fs::Permissions::from_mode(READABLE_FILE_MODE))
        .unwrap();
}

#[test]
fn unborn_repositories_have_stable_tokens_and_detect_the_first_index_write() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let path = directory.path().to_str().unwrap();
    let before = git_engine::get_repository_change_token(path).unwrap();
    assert_eq!(git_engine::get_repository_change_token(path).unwrap(), before);

    std::fs::write(directory.path().join("first.txt"), b"first\n").unwrap();
    assert_eq!(git_engine::get_repository_change_token(path).unwrap(), before);

    let mut index = repo.index().unwrap();
    index.add_path(Path::new("first.txt")).unwrap();
    index.write().unwrap();
    assert_eq!(index.len(), 1, "unborn index population");
    assert_ne!(git_engine::get_repository_change_token(path).unwrap(), before);
}

#[test]
fn watch_impact_names_only_the_checkout_a_change_touches() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    let linked = outside.path().canonicalize().unwrap().join(LINKED_WORKTREE_NAME);
    let main = fixture.directory.path().canonicalize().unwrap();
    fixture.repo.worktree(LINKED_WORKTREE_NAME, &linked, None).unwrap();
    let git_dir = main.join(".git");
    let watch = git_engine::repository_watch_relevance(fixture.path()).unwrap();
    let late = outside.path().canonicalize().unwrap().join("late");
    fixture.repo.worktree("late", &late, None).unwrap();
    let cases = [
        (main.join(TRACKED), false, false, true, Some(&main)),
        (git_dir.join("index"), false, false, true, Some(&main)),
        (git_dir.join("HEAD"), true, false, true, Some(&main)),
        (linked.join(TRACKED), false, false, false, Some(&linked)),
        (git_dir.join("worktrees/linked/index"), false, false, false, Some(&linked)),
        (git_dir.join("worktrees/linked/HEAD"), true, false, false, Some(&linked)),
        (git_dir.join("worktrees/late/index"), false, false, false, Some(&late)),
        (git_dir.join("worktrees/late/HEAD"), true, false, false, None),
        (git_dir.join("refs/heads/feature"), true, false, false, None),
        (git_dir.join("config"), true, true, false, None),
        (main.join("target/output.o"), false, false, false, None),
    ];
    let mut touched = 0;
    for (path, repository, every_checkout, current, checkout) in cases {
        let impact = watch.impact(std::slice::from_ref(&path)).unwrap();
        let expected = git_engine::RepositoryWatchImpact {
            repository,
            every_checkout,
            current,
            checkouts: checkout.into_iter().cloned().collect(),
        };
        assert_eq!(impact, expected, "{}", path.display());
        touched += impact.checkouts.len();
    }
    assert_eq!(touched, 7);
}

#[test]
fn a_checkout_token_follows_its_head_and_config_but_not_other_refs() {
    let fixture = Fixture::new();
    let token = || git_engine::get_checkout_change_token(fixture.path()).unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let quiet = token();

    fixture.repo.branch("other", &head, false).unwrap();
    assert_eq!(token(), quiet);

    fixture.repo.config().unwrap().set_str("core.excludesFile", "ignored").unwrap();
    let configured = token();
    assert_ne!(configured, quiet);

    fixture.commit("moved");
    assert_ne!(token(), configured);
}
