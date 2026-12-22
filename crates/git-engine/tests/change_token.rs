use std::path::Path;

use git2::{Repository, Signature, WorktreeAddOptions, WorktreePruneOptions};
use shared_types::{BranchWorktreeCleanliness, WorktreeUnavailableReason};

// see NGG-172
const TRACKED: &str = "tracked.txt";
const TRACKED_IGNORED: &str = "target/retained.txt";
const INITIAL: &[u8] = b"base\n";
#[cfg(unix)]
const UNREADABLE_DIRECTORY: &str = "data/private";
const CHURN_DIRECTORIES: usize = 4;
const CHURN_FILES: usize = 200;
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

    fn populate_working_tree(&self) -> usize {
        let mut written = 0;
        for index in 0..CHURN_FILES {
            let level = index % CHURN_DIRECTORIES;
            let path = format!("churn/level{level}/nested/file{index}.txt");
            self.write(&path, format!("content {index}\n").as_bytes());
            written += 1;
        }
        written
    }
}

fn count_files(root: &Path) -> usize {
    let mut total = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let metadata = std::fs::symlink_metadata(entry.path()).unwrap();
        if metadata.is_dir() && !metadata.is_symlink() {
            total += count_files(&entry.path());
        } else {
            total += 1;
        }
    }
    total
}

#[test]
fn working_tree_content_churn_is_outside_the_bounded_token() {
    let fixture = Fixture::new();
    let written = fixture.populate_working_tree();
    assert_eq!(written, CHURN_FILES, "seeded churn population");
    let before = fixture.token();
    assert_eq!(fixture.token(), before);

    fixture.write(TRACKED, b"working tree edit that only the watcher observes\n");
    fixture.write("untracked.txt", b"new\n");
    fixture.write("target/build/output.bin", b"ignored churn");
    let churned = count_files(&fixture.directory.path().join("churn"));
    assert_eq!(churned, written, "churn tree still populated during acquisition");
    assert_eq!(fixture.token(), before, "content edits do not move the metadata token");

    let status = git_engine::get_repository_status(fixture.path()).unwrap();
    assert!(!status.entries.is_empty(), "status still reports the real working-tree change");
    assert!(status.entries.iter().any(|entry| entry.path == TRACKED));
    assert!(status.entries.iter().any(|entry| entry.path.starts_with("churn")));
}

#[cfg(unix)]
#[test]
fn token_acquisition_succeeds_over_an_unreadable_working_tree_directory() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    fixture.write(&format!("{UNREADABLE_DIRECTORY}/secret.txt"), b"unreadable\n");
    let blocked = fixture.directory.path().join(UNREADABLE_DIRECTORY);
    assert_eq!(count_files(&blocked), 1, "blocked directory population before locking");
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let token = fixture.token();
    assert_eq!(fixture.token(), token, "acquisition is stable over an unreadable directory");

    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(count_files(&blocked), 1, "blocked directory population after unlocking");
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
fn configuration_writes_invalidate_the_token() {
    let fixture = Fixture::new();
    let head = fixture.repo.head().unwrap();
    let oid = head.target().unwrap();
    let name = head.shorthand().unwrap().to_string();
    fixture.repo.remote("origin", "https://example.test/repository.git").unwrap();
    fixture.repo.reference("refs/remotes/origin/main", oid, false, "fixture remote").unwrap();
    let branches = git_engine::list_branches_with_checkpoint(fixture.path(), &|| Ok(())).unwrap();
    assert_eq!(branches.len(), 2, "local and remote branch population");
    let before = fixture.token();

    let mut branch = fixture.repo.find_branch(&name, git2::BranchType::Local).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    let configured = fixture.token();
    assert_ne!(configured, before, "upstream configuration rewrote the config file");
    let listed = git_engine::list_branches_with_checkpoint(fixture.path(), &|| Ok(())).unwrap();
    assert_eq!(listed.len(), 2, "upstream configuration does not create references");
    let head_branch = listed.iter().find(|branch| branch.is_head).unwrap();
    assert_eq!(head_branch.upstream.as_deref(), Some("origin/main"));

    branch.set_upstream(None).unwrap();
    assert_ne!(fixture.token(), configured, "clearing the upstream rewrote the config file");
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

#[test]
fn worktree_lifecycle_invalidates_the_token_while_linked_content_edits_do_not() {
    let fixture = Fixture::new();
    let before = fixture.token();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.repo.branch(LINKED_WORKTREE_NAME, &head, false).unwrap();
    let path = fixture.directory.path().join("worktrees").join(LINKED_WORKTREE_NAME);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let worktree = fixture.repo.worktree(LINKED_WORKTREE_NAME, &path, Some(&options)).unwrap();
    let records = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(
        records.len(),
        EXPECTED_MAIN_AND_LINKED_WORKTREES,
        "main and linked worktree population"
    );
    let added = fixture.token();
    assert_ne!(added, before, "the worktree registry changed");

    fixture.write("worktrees/linked/tracked.txt", b"linked external edit\n");
    assert_eq!(fixture.token(), added, "linked content edits are outside the bounded token");
    assert_eq!(std::fs::read(fixture.directory.path().join(TRACKED)).unwrap(), INITIAL);

    worktree.lock(None).unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    assert!(!worktree.is_prunable(None).unwrap());
    let records = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(records.len(), EXPECTED_MAIN_AND_LINKED_WORKTREES);
    let missing = records.iter().find(|record| record.path == path.to_str().unwrap()).unwrap();
    assert!(missing.locked);
    assert!(!missing.prunable);
    assert_eq!(missing.unavailable_reason, Some(WorktreeUnavailableReason::Missing));
    let state = git_engine::get_worktree_state(fixture.path(), &missing.path).unwrap();
    assert_eq!(state.worktree.unavailable_reason, Some(WorktreeUnavailableReason::Missing));
    assert!(!state.worktree.is_current);
    let locked_missing = fixture.token();
    assert_ne!(locked_missing, added);
    assert_eq!(fixture.token(), locked_missing);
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

    std::fs::create_dir(&path).unwrap();
    let records = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(records.len(), EXPECTED_MAIN_AND_LINKED_WORKTREES);
    let invalid = records.iter().find(|record| record.path == missing.path).unwrap();
    assert_eq!(invalid.unavailable_reason, Some(WorktreeUnavailableReason::InvalidRepository));
    assert_eq!(invalid.locked, missing.locked);
    assert_eq!(invalid.prunable, missing.prunable);
    assert_eq!(invalid.branch_name, missing.branch_name);
    assert_eq!(invalid.head_oid, missing.head_oid);
    assert_ne!(fixture.token(), locked_missing, "a changed unavailable reason moves the token");
    std::fs::remove_dir(&path).unwrap();

    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    worktree.unlock().unwrap();
    worktree.prune(Some(&mut options)).unwrap();
    assert_ne!(fixture.token(), added, "pruning the worktree changed the registry");
    assert_eq!(git_engine::list_worktrees(fixture.path()).unwrap().len(), 1);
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
fn missing_repository_returns_a_typed_error() {
    let directory = tempfile::tempdir().unwrap();
    let error =
        git_engine::get_repository_change_token(directory.path().to_str().unwrap()).unwrap_err();
    assert!(shared_errors::is_repository_unavailable_code(error.code()));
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
    let cases = [
        (main.join(TRACKED), false, true, Some(&main)),
        (git_dir.join("index"), false, true, Some(&main)),
        (linked.join(TRACKED), false, false, Some(&linked)),
        (git_dir.join("worktrees/linked/index"), false, false, Some(&linked)),
        (git_dir.join("worktrees/linked/HEAD"), true, false, None),
        (git_dir.join("refs/heads/feature"), true, false, None),
        (main.join("target/output.o"), false, false, None),
    ];
    let mut touched = 0;
    for (path, repository, current, checkout) in cases {
        let impact = watch.impact(std::slice::from_ref(&path)).unwrap();
        let expected = git_engine::RepositoryWatchImpact {
            repository,
            current,
            checkouts: checkout.into_iter().cloned().collect(),
        };
        assert_eq!(impact, expected, "{}", path.display());
        touched += impact.checkouts.len();
    }
    assert_eq!(touched, 4);
}
