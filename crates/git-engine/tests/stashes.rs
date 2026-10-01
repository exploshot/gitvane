use std::path::Path;
use std::sync::Once;

use git2::{ConfigLevel, Repository, Signature};
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{
    StashApplyRequest, StashDropRequest, StashListing, StashPopRequest, StashSaveRequest,
};

const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const HEAD_REF: &str = "HEAD";
const README_FILE: &str = "README.md";
const README_BODY: &str = "root\n";
const UNTRACKED_FILE: &str = "untracked.txt";
const UNTRACKED_BODY: &str = "untracked\n";
const STASH_BODY: &str = "stash content\n";
const WORKTREE_BODY: &str = "worktree content\n";
const NO_CONFIG_SEARCH_PATH: &str = "";
const MERGE_BASE_BODY: &str = "line one\nline two\nline three\n";
const STASH_LINE_BODY: &str = "stash line one\nline two\nline three\n";
const HEAD_LINE_BODY: &str = "head line one\nline two\nline three\n";
const CONFLICT_MARKER: &str = "<<<<<<<";
const NOTES_FILE: &str = "notes.txt";
const NOTES_BASE_BODY: &str = "note one\nnote two\nnote three\n";
const NOTES_STASH_BODY: &str = "stash note one\nnote two\nnote three\n";
const NOTES_HEAD_BODY: &str = "note one\nnote two\nhead note three\n";

static ISOLATE_CONFIG: Once = Once::new();

fn isolate_ambient_git_config() {
    ISOLATE_CONFIG.call_once(|| {
        for level in [ConfigLevel::System, ConfigLevel::Global, ConfigLevel::XDG] {
            unsafe {
                git2::opts::set_search_path(level, NO_CONFIG_SEARCH_PATH).unwrap();
            }
        }
    });
}

fn signature() -> Signature<'static> {
    Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).unwrap()
}

fn commit(repository: &Repository, message: &str) -> git2::Oid {
    let mut index = repository.index().unwrap();
    index.read(true).unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let author = signature();
    let parents = match repository.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let borrowed: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repository.commit(Some(HEAD_REF), &author, &author, message, &tree, &borrowed).unwrap()
}

fn commit_readme_change(fixture: &Fixture, message: &str) {
    let mut index = fixture.repository.index().unwrap();
    index.add_path(Path::new(README_FILE)).unwrap();
    index.write().unwrap();
    commit(&fixture.repository, message);
}

fn stage_readme_change(fixture: &Fixture, body: &str) {
    stage_file_change(fixture, README_FILE, body);
}

fn stage_file_change(fixture: &Fixture, relative: &str, body: &str) {
    write_file(fixture.directory.path(), relative, body);
    let mut index = fixture.repository.index().unwrap();
    index.add_path(Path::new(relative)).unwrap();
    index.write().unwrap();
}

fn write_file(root: &Path, relative: &str, body: &str) {
    let target = root.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(target, body).unwrap();
}

fn configure_identity(repository: &Repository) {
    let mut config = repository.config().unwrap();
    config.set_str("user.name", AUTHOR_NAME).unwrap();
    config.set_str("user.email", AUTHOR_EMAIL).unwrap();
}

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
}

impl Fixture {
    fn new() -> Self {
        isolate_ambient_git_config();
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        configure_identity(&repository);
        write_file(directory.path(), README_FILE, README_BODY);
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(README_FILE)).unwrap();
        index.write().unwrap();
        let fixture = Self { directory, repository };
        commit(&fixture.repository, "root commit");
        fixture
    }

    fn path_argument(&self) -> String {
        self.directory.path().to_string_lossy().to_string()
    }

    fn overwrite_readme(&self, body: &str) {
        write_file(self.directory.path(), README_FILE, body);
    }

    fn read_readme(&self) -> String {
        std::fs::read_to_string(self.directory.path().join(README_FILE)).unwrap()
    }

    fn add_untracked_file(&self) {
        write_file(self.directory.path(), UNTRACKED_FILE, UNTRACKED_BODY);
    }

    fn untracked_file_exists(&self) -> bool {
        self.directory.path().join(UNTRACKED_FILE).exists()
    }

    fn head_oid(&self) -> git2::Oid {
        self.repository.head().unwrap().peel_to_commit().unwrap().id()
    }
}

fn save_request() -> StashSaveRequest {
    StashSaveRequest { message: None, include_untracked: false, keep_index: false }
}

#[test]
fn status_snapshot_hashes_selected_dirty_file_without_writing_blob() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(WORKTREE_BODY);
    fixture.add_untracked_file();
    let oid =
        git2::Oid::hash_file(git2::ObjectType::Blob, fixture.directory.path().join(README_FILE))
            .unwrap();
    let odb = fixture.repository.odb().unwrap();
    assert!(!odb.exists(oid));

    let snapshot =
        git_engine::get_status_snapshot(&fixture.path_argument(), &[README_FILE.to_owned()])
            .unwrap();

    assert_eq!(snapshot.status.entries.len(), 2);
    assert_eq!(snapshot.identities.len(), 1);
    assert_eq!(snapshot.identities[0].path, README_FILE);
    let expected_oid = oid.to_string();
    assert_eq!(snapshot.identities[0].workdir_oid.as_deref(), Some(expected_oid.as_str()));
    assert!(!odb.exists(oid));
}

#[test]
fn status_snapshot_hashes_selected_clean_stash_path() {
    let fixture = Fixture::new();
    let snapshot =
        git_engine::get_status_snapshot(&fixture.path_argument(), &[README_FILE.to_owned()])
            .unwrap();

    assert_eq!(snapshot.identities.len(), 1);
    assert_eq!(snapshot.identities[0].path, README_FILE);
    let expected =
        git2::Oid::hash_file(git2::ObjectType::Blob, fixture.directory.path().join(README_FILE))
            .unwrap()
            .to_string();
    assert_eq!(snapshot.identities[0].workdir_oid.as_deref(), Some(expected.as_str()));
}

#[cfg(unix)]
#[test]
fn status_snapshot_only_requires_read_access_to_selected_paths() {
    use std::os::unix::fs::PermissionsExt;

    assert_ne!(unsafe { libc::geteuid() }, 0, "requires a non-root test runner");
    let fixture = Fixture::new();
    fixture.overwrite_readme(WORKTREE_BODY);
    fixture.add_untracked_file();
    let unreadable = fixture.directory.path().join(UNTRACKED_FILE);
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(std::fs::File::open(&unreadable).is_err());

    let snapshot =
        git_engine::get_status_snapshot(&fixture.path_argument(), &[README_FILE.to_owned()])
            .unwrap();
    assert_eq!(snapshot.identities.len(), 1);
    assert_eq!(snapshot.identities[0].path, README_FILE);
    assert!(
        git_engine::get_status_snapshot(&fixture.path_argument(), &[UNTRACKED_FILE.to_owned()])
            .is_err()
    );

    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn save_stash_lists_the_new_entry() {
    let fixture = Fixture::new();
    let head_before = fixture.head_oid();
    fixture.overwrite_readme(STASH_BODY);

    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();
    assert_eq!(entry.index, 0);
    assert_eq!(entry.untracked_parent_oid, None);
    assert!(entry.branch_name.is_some(), "expected a branch name derived from the stash message");
    assert_eq!(
        entry.parent_oid,
        head_before.to_string(),
        "stash parent_oid must be the pre-stash HEAD"
    );
    assert_eq!(fixture.read_readme(), README_BODY, "working tree must revert to HEAD after stash");

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].oid, entry.oid);
    assert_eq!(listing.entries[0].parent_oid, entry.parent_oid);
}

#[test]
fn save_stash_with_untracked_removes_new_files() {
    let fixture = Fixture::new();
    fixture.add_untracked_file();

    let request = StashSaveRequest { message: None, include_untracked: true, keep_index: false };
    git_engine::save_stash(&fixture.path_argument(), &request).unwrap();

    assert!(!fixture.untracked_file_exists(), "untracked file must be stashed away");

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1);
}

#[test]
fn apply_stash_restores_changes_and_keeps_entry() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    let request = StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let listing = git_engine::apply_stash(&fixture.path_argument(), &request).unwrap();

    assert_eq!(fixture.read_readme(), STASH_BODY);
    assert_eq!(listing.entries.len(), 1, "apply must not drop the stash entry");
}

#[test]
fn pop_stash_restores_changes_and_removes_entry() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    let request = StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let listing = git_engine::pop_stash(&fixture.path_argument(), &request).unwrap();

    assert_eq!(fixture.read_readme(), STASH_BODY);
    assert!(listing.entries.is_empty(), "pop must remove the stash entry");
}

#[test]
fn drop_stash_removes_entry_without_touching_worktree() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    let request = StashDropRequest { index: 0, oid: entry.oid };
    let listing = git_engine::drop_stash(&fixture.path_argument(), &request).unwrap();

    assert!(listing.entries.is_empty());
    assert_eq!(fixture.read_readme(), README_BODY, "drop must not touch the working tree");
}

#[test]
fn drop_stash_rejects_stale_oid_when_another_stash_was_prepended() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(STASH_BODY);
    let first = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(WORKTREE_BODY);
    git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    let listing_before = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing_before.entries.len(), 2, "expected both stashes to be present");

    let stale_request = StashDropRequest { index: 0, oid: first.oid.clone() };
    let error = git_engine::drop_stash(&fixture.path_argument(), &stale_request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::EntryMoved { index: 0, expected_oid, actual_oid },
            ..
        } => {
            assert_eq!(expected_oid, first.oid, "expected_oid must echo the stale caller oid");
            assert_ne!(actual_oid, expected_oid, "actual_oid must differ from the stale oid");
        }
        other => panic!("expected EntryMoved, got {other:?}"),
    }

    let listing_after = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing_after.entries.len(), 2, "a refused drop must not remove either entry");
}

#[test]
fn apply_stash_rejects_out_of_range_index() {
    let fixture = Fixture::new();

    let request = StashApplyRequest { index: 3, oid: String::new(), reinstate_index: false };
    let error = git_engine::apply_stash(&fixture.path_argument(), &request).unwrap_err();

    assert!(
        matches!(
            error,
            Error::StashMutationRefused {
                reason: StashMutationRefusal::IndexOutOfRange { index: 3, count: 0 },
                ..
            }
        ),
        "expected IndexOutOfRange, got {error:?}"
    );
}

#[test]
fn save_stash_rejects_when_nothing_to_stash() {
    let fixture = Fixture::new();

    let error = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap_err();

    assert!(
        matches!(
            error,
            Error::StashMutationRefused { reason: StashMutationRefusal::NoLocalChanges, .. }
        ),
        "expected NoLocalChanges, got {error:?}"
    );
}

#[test]
fn apply_stash_conflict_leaves_head_and_worktree_unchanged() {
    let fixture = Fixture::new();
    let head_before = fixture.head_oid();

    fixture.overwrite_readme(STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(WORKTREE_BODY);

    let request = StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::apply_stash(&fixture.path_argument(), &request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::LocalChangesWouldBeOverwritten { paths },
            ..
        } => {
            assert_eq!(paths, vec![README_FILE.to_owned()]);
        }
        other => panic!("expected LocalChangesWouldBeOverwritten, got {other:?}"),
    }

    assert_eq!(fixture.read_readme(), WORKTREE_BODY, "worktree must be untouched on conflict");
    assert_eq!(fixture.head_oid(), head_before, "HEAD must be untouched on conflict");

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a conflicted apply must retain the stash entry");
}

#[test]
fn apply_stash_untracked_collision_reports_conflict_before_mutating() {
    let fixture = Fixture::new();
    let head_before = fixture.head_oid();
    fixture.add_untracked_file();

    let request = StashSaveRequest { message: None, include_untracked: true, keep_index: false };
    let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();
    assert!(
        !fixture.untracked_file_exists(),
        "stashing an untracked file must remove it from the worktree"
    );

    write_file(fixture.directory.path(), UNTRACKED_FILE, WORKTREE_BODY);

    let apply_request = StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::apply_stash(&fixture.path_argument(), &apply_request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::ConflictsOnApply { paths },
            ..
        } => {
            assert_eq!(paths, vec![UNTRACKED_FILE.to_owned()]);
        }
        other => panic!("expected ConflictsOnApply, got {other:?}"),
    }

    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join(UNTRACKED_FILE)).unwrap(),
        WORKTREE_BODY,
        "the colliding untracked file must be untouched when the checkout aborts pre-write"
    );
    assert_eq!(fixture.head_oid(), head_before, "HEAD must be untouched on conflict");

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a conflicted apply must retain the stash entry");
}

#[test]
fn pop_stash_untracked_collision_reports_conflict_before_mutating() {
    let fixture = Fixture::new();
    let head_before = fixture.head_oid();
    fixture.add_untracked_file();

    let request = StashSaveRequest { message: None, include_untracked: true, keep_index: false };
    let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();

    write_file(fixture.directory.path(), UNTRACKED_FILE, WORKTREE_BODY);

    let pop_request = StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::pop_stash(&fixture.path_argument(), &pop_request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::ConflictsOnApply { paths },
            ..
        } => {
            assert_eq!(paths, vec![UNTRACKED_FILE.to_owned()]);
        }
        other => panic!("expected ConflictsOnApply, got {other:?}"),
    }

    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join(UNTRACKED_FILE)).unwrap(),
        WORKTREE_BODY,
        "the colliding untracked file must be untouched when the checkout aborts pre-write"
    );
    assert_eq!(fixture.head_oid(), head_before, "HEAD must be untouched on conflict");

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a conflicted pop must retain the stash entry");
}

#[test]
fn apply_stash_index_conflict_retains_entry_and_leaves_worktree_conflicted() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(MERGE_BASE_BODY);
    commit_readme_change(&fixture, "multi-line base");

    fixture.overwrite_readme(STASH_LINE_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(HEAD_LINE_BODY);
    commit_readme_change(&fixture, "advance head");

    let request = StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::apply_stash(&fixture.path_argument(), &request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::ConflictsOnApply { paths },
            ..
        } => {
            assert!(paths.iter().any(|path| path == README_FILE), "paths were {paths:?}");
        }
        other => panic!("expected ConflictsOnApply, got {other:?}"),
    }

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a conflicted apply must retain the stash entry");

    let worktree = fixture.read_readme();
    assert!(
        worktree.contains(CONFLICT_MARKER),
        "worktree must carry conflict markers, got {worktree:?}"
    );
}

#[test]
fn pop_stash_index_conflict_retains_entry_and_leaves_worktree_conflicted() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(MERGE_BASE_BODY);
    commit_readme_change(&fixture, "multi-line base");

    fixture.overwrite_readme(STASH_LINE_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(HEAD_LINE_BODY);
    commit_readme_change(&fixture, "advance head");

    let request = StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::pop_stash(&fixture.path_argument(), &request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::ConflictsOnApply { paths },
            ..
        } => {
            assert!(paths.iter().any(|path| path == README_FILE), "paths were {paths:?}");
        }
        other => panic!("expected ConflictsOnApply, got {other:?}"),
    }

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a conflicted pop must retain the stash entry");

    let worktree = fixture.read_readme();
    assert!(
        worktree.contains(CONFLICT_MARKER),
        "worktree must carry conflict markers, got {worktree:?}"
    );
}

enum ReinstateOp {
    Apply,
    Pop,
}

impl ReinstateOp {
    fn run(&self, repo_path: &str, oid: String) -> Result<StashListing, Error> {
        match self {
            ReinstateOp::Apply => {
                let request = StashApplyRequest { index: 0, oid, reinstate_index: true };
                git_engine::apply_stash(repo_path, &request)
            }
            ReinstateOp::Pop => {
                let request = StashPopRequest { index: 0, oid, reinstate_index: true };
                git_engine::pop_stash(repo_path, &request)
            }
        }
    }
}

fn assert_reinstate_index_conflict_names_the_path(op: ReinstateOp) {
    let fixture = Fixture::new();
    fixture.overwrite_readme(MERGE_BASE_BODY);
    commit_readme_change(&fixture, "multi-line base");

    stage_readme_change(&fixture, STASH_LINE_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(HEAD_LINE_BODY);
    commit_readme_change(&fixture, "advance head");
    let head_before = fixture.head_oid();

    let error = op.run(&fixture.path_argument(), entry.oid.clone()).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::ConflictsOnApply { paths },
            ..
        } => {
            assert_eq!(
                paths,
                vec![README_FILE.to_string()],
                "expected exactly the reinstate-index conflict path"
            );
        }
        other => panic!("expected ConflictsOnApply, got {other:?}"),
    }

    assert_eq!(
        fixture.read_readme(),
        HEAD_LINE_BODY,
        "worktree must be untouched: libgit2 fails before checkout runs"
    );
    assert_eq!(fixture.head_oid(), head_before, "HEAD must be untouched on conflict");
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    assert!(!index.has_conflicts(), "index must be untouched: the merge never reached checkout");

    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a conflicted apply/pop must retain the stash entry");
    assert_eq!(listing.entries[0].oid, entry.oid, "must not drop the stash on conflict");
}

#[test]
fn apply_stash_reinstate_index_conflict_names_the_path_before_any_checkout() {
    assert_reinstate_index_conflict_names_the_path(ReinstateOp::Apply);
}

#[test]
fn pop_stash_reinstate_index_conflict_names_the_path_before_any_checkout() {
    assert_reinstate_index_conflict_names_the_path(ReinstateOp::Pop);
}

#[test]
fn reinstate_index_conflict_excludes_a_path_that_merges_cleanly() {
    let fixture = Fixture::new();
    stage_file_change(&fixture, README_FILE, MERGE_BASE_BODY);
    stage_file_change(&fixture, NOTES_FILE, NOTES_BASE_BODY);
    commit(&fixture.repository, "multi-line base");

    stage_readme_change(&fixture, STASH_LINE_BODY);
    stage_file_change(&fixture, NOTES_FILE, NOTES_STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    stage_readme_change(&fixture, HEAD_LINE_BODY);
    stage_file_change(&fixture, NOTES_FILE, NOTES_HEAD_BODY);
    commit(&fixture.repository, "advance head");

    let request = StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: true };
    let error = git_engine::apply_stash(&fixture.path_argument(), &request).unwrap_err();

    match error {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::ConflictsOnApply { paths },
            ..
        } => {
            assert_eq!(
                paths,
                vec![README_FILE.to_string()],
                "notes.txt changed on both sides but on different lines and must merge cleanly"
            );
        }
        other => panic!("expected ConflictsOnApply, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn pop_stash_non_utf8_conflict_refuses_and_retains_the_exact_entry() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let relative = Path::new(OsStr::from_bytes(b"conflict-\xff.txt"));
    let absolute = fixture.directory.path().join(relative);
    let stage = || {
        let mut index = fixture.repository.index().unwrap();
        index.add_path(relative).unwrap();
        index.write().unwrap();
    };
    std::fs::write(&absolute, MERGE_BASE_BODY).unwrap();
    stage();
    commit(&fixture.repository, "non UTF-8 base");
    std::fs::write(&absolute, STASH_LINE_BODY).unwrap();
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();
    std::fs::write(&absolute, HEAD_LINE_BODY).unwrap();
    stage();
    commit(&fixture.repository, "advance non UTF-8 head");

    let request =
        StashPopRequest { index: entry.index, oid: entry.oid.clone(), reinstate_index: false };
    let error = git_engine::pop_stash(&fixture.path_argument(), &request).unwrap_err();
    assert!(
        matches!(&error, Error::Validation { reason } if reason.starts_with("stash conflict path is not valid UTF-8")),
        "unexpected refusal: {error:?}"
    );
    let mut resulting_index = fixture.repository.index().unwrap();
    resulting_index.read(true).unwrap();
    assert!(resulting_index.has_conflicts());
    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].oid, entry.oid);
}

#[test]
fn untracked_only_stash_previews_its_third_parent_against_empty_tree() {
    assert_stash_preview(false);
}

#[test]
fn mixed_stash_previews_tracked_and_untracked_trees_separately() {
    assert_stash_preview(true);
}

fn assert_stash_preview(with_tracked_changes: bool) {
    let fixture = Fixture::new();
    if with_tracked_changes {
        fixture.overwrite_readme(STASH_BODY);
    }
    fixture.add_untracked_file();
    let path = fixture.path_argument();
    let request = StashSaveRequest { message: None, include_untracked: true, keep_index: false };
    let saved = git_engine::save_stash(&path, &request).unwrap();
    let listing = git_engine::list_stashes(&path).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let entry = &listing.entries[0];
    assert_eq!(saved.untracked_parent_oid, entry.untracked_parent_oid);
    let untracked_oid = entry.untracked_parent_oid.as_ref().expect("third parent required");
    let stash_commit =
        fixture.repository.find_commit(git2::Oid::from_str(&entry.oid).unwrap()).unwrap();
    assert_eq!(stash_commit.parent_count(), 3);
    assert_eq!(*untracked_oid, stash_commit.parent_id(2).unwrap().to_string());
    let tracked = git_engine::get_diff(
        &path,
        &shared_types::DiffTarget::TreeToTree {
            old_sha: entry.parent_oid.clone(),
            new_sha: entry.oid.clone(),
        },
    )
    .unwrap();
    assert_eq!(tracked.len(), usize::from(with_tracked_changes));
    if with_tracked_changes {
        assert_eq!(tracked[0].new_path.as_deref(), Some(README_FILE));
        assert!(!tracked[0].hunks.is_empty());
        assert!(
            tracked[0]
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .any(|line| line.content == STASH_BODY)
        );
    }
    let untracked = git_engine::get_diff(
        &path,
        &shared_types::DiffTarget::EmptyTreeToTree { new_sha: untracked_oid.clone() },
    )
    .unwrap();
    assert_eq!(untracked.len(), 1);
    assert_eq!(untracked[0].new_path.as_deref(), Some(UNTRACKED_FILE));
    assert_eq!(untracked[0].status, shared_types::DiffFileStatus::Added);
    assert!(!untracked[0].hunks.is_empty());
    assert!(
        untracked[0]
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .any(|line| line.content == UNTRACKED_BODY)
    );
}
