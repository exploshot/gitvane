use std::path::Path;

use git2::Repository;
use shared_errors::{Error, IndexMark, StashMutationRefusal};
use shared_types::{StashApplyRequest, StashDropRequest, StashPopRequest, StashSaveRequest};
use test_support::{
    commit_index, configure_identity, isolate_ambient_git_config, signature, write_file,
};

const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const README_FILE: &str = "README.md";
const README_BODY: &str = "root\n";
const UNTRACKED_FILE: &str = "untracked.txt";
const UNTRACKED_BODY: &str = "untracked\n";
const STASH_BODY: &str = "stash content\n";
const WORKTREE_BODY: &str = "worktree content\n";
const MERGE_BASE_BODY: &str = "line one\nline two\nline three\n";
const STASH_LINE_BODY: &str = "stash line one\nline two\nline three\n";
const HEAD_LINE_BODY: &str = "head line one\nline two\nline three\n";
const CONFLICT_MARKER: &str = "<<<<<<<";

fn commit(repository: &Repository, message: &str) -> git2::Oid {
    repository.index().unwrap().read(true).unwrap();
    commit_index(repository, message, &signature(AUTHOR_NAME, AUTHOR_EMAIL))
}

fn commit_readme_change(fixture: &Fixture, message: &str) {
    let mut index = fixture.repository.index().unwrap();
    index.add_path(Path::new(README_FILE)).unwrap();
    index.write().unwrap();
    commit(&fixture.repository, message);
}

fn stage_readme_change(fixture: &Fixture, body: &str) {
    test_support::write_and_stage(&fixture.repository, README_FILE, body);
}

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
}

impl Fixture {
    fn new() -> Self {
        isolate_ambient_git_config();
        let (directory, repository) = test_support::repository();
        configure_identity(&repository, AUTHOR_NAME, AUTHOR_EMAIL);
        write_file(directory.path(), README_FILE, README_BODY);
        test_support::stage(&repository, README_FILE);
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
    StashSaveRequest {
        message: None,
        include_untracked: false,
        keep_index: false,
        paths: Vec::new(),
    }
}

#[test]
fn save_stash_with_untracked_removes_new_files() {
    let fixture = Fixture::new();
    fixture.add_untracked_file();

    let request = StashSaveRequest {
        message: None,
        include_untracked: true,
        keep_index: false,
        paths: Vec::new(),
    };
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
    let listing = git_engine::pop_stash(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(fixture.read_readme(), STASH_BODY);
    assert!(listing.entries.is_empty(), "pop must remove the stash entry");
}

#[test]
fn drop_stash_removes_entry_without_touching_worktree() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    let request = StashDropRequest { index: 0, oid: entry.oid };
    let listing = git_engine::drop_stash(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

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
    let error = git_engine::drop_stash(
        &fixture.path_argument(),
        &stale_request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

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
fn pop_stash_untracked_collision_reports_conflict_before_mutating() {
    let fixture = Fixture::new();
    let head_before = fixture.head_oid();
    fixture.add_untracked_file();

    let request = StashSaveRequest {
        message: None,
        include_untracked: true,
        keep_index: false,
        paths: Vec::new(),
    };
    let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();

    write_file(fixture.directory.path(), UNTRACKED_FILE, WORKTREE_BODY);

    let pop_request = StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::pop_stash(
        &fixture.path_argument(),
        &pop_request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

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
fn pop_stash_index_conflict_retains_entry_and_leaves_worktree_conflicted() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(MERGE_BASE_BODY);
    commit_readme_change(&fixture, "multi-line base");

    fixture.overwrite_readme(STASH_LINE_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(HEAD_LINE_BODY);
    commit_readme_change(&fixture, "advance head");

    let request = StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::pop_stash(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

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

#[test]
fn pop_stash_reinstate_index_conflict_names_the_path_before_any_checkout() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(MERGE_BASE_BODY);
    commit_readme_change(&fixture, "multi-line base");

    stage_readme_change(&fixture, STASH_LINE_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    fixture.overwrite_readme(HEAD_LINE_BODY);
    commit_readme_change(&fixture, "advance head");
    let head_before = fixture.head_oid();

    let request = StashPopRequest { index: 0, oid: entry.oid.clone(), reinstate_index: true };
    let error = git_engine::pop_stash(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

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
fn mixed_stash_previews_tracked_and_untracked_trees_separately() {
    let fixture = Fixture::new();
    fixture.overwrite_readme(STASH_BODY);
    fixture.add_untracked_file();
    let path = fixture.path_argument();
    let request = StashSaveRequest {
        message: None,
        include_untracked: true,
        keep_index: false,
        paths: Vec::new(),
    };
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
    assert_eq!(tracked.len(), 1);
    assert_eq!(tracked[0].new_path.as_deref(), Some(README_FILE));
    assert!(!tracked[0].hunks.is_empty());
    assert!(
        tracked[0].hunks.iter().flat_map(|hunk| &hunk.lines).any(|line| line.content == STASH_BODY)
    );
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

#[test]
fn apply_stash_keeps_an_ignored_file_at_a_stashed_path() {
    let fixture = Fixture::new();
    test_support::write_and_stage(&fixture.repository, UNTRACKED_FILE, STASH_BODY);
    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();
    write_file(fixture.directory.path(), ".gitignore", UNTRACKED_FILE);
    write_file(fixture.directory.path(), UNTRACKED_FILE, WORKTREE_BODY);

    let request = StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false };
    let error = git_engine::apply_stash(&fixture.path_argument(), &request).unwrap_err();

    assert!(
        matches!(
            &error,
            Error::StashMutationRefused {
                reason: StashMutationRefusal::LocalChangesWouldBeOverwritten { paths },
                ..
            } if *paths == [UNTRACKED_FILE]
        ),
        "{error:?}"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join(UNTRACKED_FILE)).unwrap(),
        WORKTREE_BODY
    );
}

#[test]
fn save_stash_refuses_to_delete_files_in_a_folder_that_it_does_not_save() {
    const KEPT: &str = "[slug]/inner/notes.txt";
    const IGNORED: &str = "[slug]/inner/cache/";
    const IGNORED_FILE: &str = "[slug]/inner/cache/trace.log";
    const REPLACED: &str = "README.md/notes.txt";
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let save = |include_untracked| {
        let request = StashSaveRequest { include_untracked, ..save_request() };
        git_engine::save_stash(&fixture.path_argument(), &request)
    };
    let refused_paths = |include_untracked| match save(include_untracked).unwrap_err() {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::UnsavedFilesInUntrackedFolder { paths },
            ..
        } => paths,
        error => panic!("{error:?}"),
    };
    write_file(root, ".gitignore", "cache/\n");
    write_file(root, KEPT, UNTRACKED_BODY);
    write_file(root, IGNORED_FILE, UNTRACKED_BODY);

    assert_eq!(refused_paths(true), [IGNORED]);
    assert!(root.join(IGNORED_FILE).exists());

    std::fs::remove_dir_all(root.join(IGNORED)).unwrap();
    save(true).unwrap();
    assert!(!root.join(KEPT).exists());

    std::fs::remove_file(root.join(README_FILE)).unwrap();
    write_file(root, REPLACED, UNTRACKED_BODY);
    assert_eq!(refused_paths(false), [REPLACED]);
    assert!(root.join(REPLACED).exists());
}

fn replaced_paths(fixture: &Fixture, include_untracked: bool) -> Vec<String> {
    let request = StashSaveRequest { include_untracked, ..save_request() };
    match git_engine::save_stash(&fixture.path_argument(), &request).unwrap_err() {
        Error::StashMutationRefused {
            reason: StashMutationRefusal::UntrackedFilesReplaced { paths },
            ..
        } => paths,
        error => panic!("{error:?}"),
    }
}

#[test]
fn save_stash_refuses_to_overwrite_a_changed_file_that_is_now_ignored() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    write_file(root, ".gitignore", README_FILE);
    test_support::git(root, &["rm", "--cached", "--quiet", README_FILE]);
    fixture.overwrite_readme(WORKTREE_BODY);

    assert_eq!(replaced_paths(&fixture, true), [README_FILE]);
    assert_eq!(replaced_paths(&fixture, false), [README_FILE]);
    assert_eq!(fixture.read_readme(), WORKTREE_BODY);

    fixture.overwrite_readme(README_BODY);
    git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();
    assert_eq!(fixture.read_readme(), README_BODY);
}

#[test]
fn save_stash_never_loses_a_file_that_replaced_or_left_a_tracked_folder() {
    const FOLDER: &str = "docs";
    const TRACKED: &str = "docs/guide.txt";
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let save = StashSaveRequest { include_untracked: true, ..save_request() };
    test_support::write_and_stage(&fixture.repository, TRACKED, README_BODY);
    commit(&fixture.repository, "add a folder");

    test_support::git(root, &["rm", "--cached", "--quiet", TRACKED]);
    write_file(root, TRACKED, WORKTREE_BODY);
    assert_eq!(replaced_paths(&fixture, false), [TRACKED]);
    assert_eq!(std::fs::read_to_string(root.join(TRACKED)).unwrap(), WORKTREE_BODY);

    std::fs::remove_dir_all(root.join(FOLDER)).unwrap();
    write_file(root, FOLDER, WORKTREE_BODY);
    assert_eq!(replaced_paths(&fixture, false), [FOLDER]);
    assert_eq!(std::fs::read_to_string(root.join(FOLDER)).unwrap(), WORKTREE_BODY);

    git_engine::save_stash(&fixture.path_argument(), &save).unwrap();
    test_support::git(root, &["cat-file", "-e", "stash@{0}^3:docs"]);
    assert_eq!(std::fs::read_to_string(root.join(TRACKED)).unwrap(), README_BODY);

    test_support::git(root, &["update-index", "--assume-unchanged", TRACKED]);
    std::fs::remove_dir_all(root.join(FOLDER)).unwrap();
    write_file(root, FOLDER, WORKTREE_BODY);
    fixture.overwrite_readme(WORKTREE_BODY);
    assert_eq!(replaced_paths(&fixture, false), [FOLDER]);
}

#[test]
fn save_stash_refuses_a_marked_edit_and_accepts_an_absent_sparse_file() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let save = || git_engine::save_stash(&fixture.path_argument(), &save_request());
    test_support::write_and_stage(&fixture.repository, UNTRACKED_FILE, UNTRACKED_BODY);
    test_support::git(root, &["update-index", "--skip-worktree", README_FILE]);
    fixture.overwrite_readme(WORKTREE_BODY);

    let error = save().unwrap_err();
    assert!(
        matches!(
            &error,
            Error::StashMutationRefused {
                reason:
                    StashMutationRefusal::MarkedFilesChanged { mark: IndexMark::SkipWorktree, paths },
                ..
            } if *paths == [README_FILE]
        ),
        "{error:?}"
    );
    assert_eq!(fixture.read_readme(), WORKTREE_BODY);

    std::fs::remove_file(root.join(README_FILE)).unwrap();
    save().unwrap();
}

#[test]
fn a_submodule_conflict_refuses_a_stash_apply_as_a_conflict() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let signature = git2::Signature::now("Stash", "stash@example.test").unwrap();
    let commit = |parents: &[git2::Oid], text: &str, module: char| {
        let mut builder = repository.treebuilder(None).unwrap();
        let blob = repository.blob(text.as_bytes()).unwrap();
        builder.insert("a.txt", blob, git2::FileMode::Blob.into()).unwrap();
        let target = git2::Oid::from_str(&module.to_string().repeat(40)).unwrap();
        builder.insert("module", target, git2::FileMode::Commit.into()).unwrap();
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let parents: Vec<_> =
            parents.iter().map(|id| repository.find_commit(*id).unwrap()).collect();
        let parents: Vec<_> = parents.iter().collect();
        repository.commit(None, &signature, &signature, "fixture", &tree, &parents).unwrap()
    };
    let base = commit(&[], "base\n", '1');
    let index_side = commit(&[base], "base\n", '1');
    let stashed = commit(&[base, index_side], "stashed\n", '2');
    let head = commit(&[base], "base\n", '3');
    repository.reference("refs/heads/main", head, true, "head").unwrap();
    repository.set_head("refs/heads/main").unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repository.checkout_head(Some(&mut checkout)).unwrap();
    repository.reference_ensure_log("refs/stash").unwrap();
    repository.reference("refs/stash", stashed, true, "On main: fixture").unwrap();

    let error = git_engine::apply_stash(
        directory.path().to_str().unwrap(),
        &shared_types::StashApplyRequest {
            index: 0,
            oid: stashed.to_string(),
            reinstate_index: false,
        },
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            shared_errors::Error::StashMutationRefused {
                reason: shared_errors::StashMutationRefusal::ConflictsOnApply { .. },
                ..
            }
        ),
        "{error:?}"
    );
}

fn held(file: &Path) -> Vec<u8> {
    match std::fs::read_link(file) {
        Ok(target) => target.into_os_string().into_encoded_bytes(),
        Err(_) => std::fs::read(file).unwrap(),
    }
}

#[test]
fn pop_stash_keeps_the_entry_when_an_untracked_file_was_committed_since() {
    type Place = fn(&Path, &str);
    let text: Place = |path, side| std::fs::write(path, format!("{side}\n")).unwrap();
    let binary: Place = |path, side| std::fs::write(path, format!("\0{side}")).unwrap();
    let link: Place = |path, side| std::os::unix::fs::symlink(side, path).unwrap();
    let cases =
        [(text, "committed"), (binary, "committed"), (link, "committed"), (text, "stashed")];
    for (place, committed) in cases {
        let fixture = Fixture::new();
        let file = fixture.directory.path().join(UNTRACKED_FILE);
        place(&file, "stashed");
        let request = StashSaveRequest {
            message: None,
            include_untracked: true,
            keep_index: false,
            paths: Vec::new(),
        };
        let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();
        place(&file, committed);
        let mut index = fixture.repository.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(UNTRACKED_FILE)).unwrap();
        index.write().unwrap();
        commit(&fixture.repository, "the same name");
        let before = held(&file);
        let would_conflict =
            git_engine::stash_apply_would_conflict(&fixture.path_argument(), &entry.oid).unwrap();

        let popped = git_engine::pop_stash(
            &fixture.path_argument(),
            &StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );

        let entries = git_engine::list_stashes(&fixture.path_argument()).unwrap().entries;
        if committed == "stashed" {
            assert!(!would_conflict);
            popped.unwrap();
            assert!(entries.is_empty());
            continue;
        }
        assert!(would_conflict);
        assert!(
            matches!(
                &popped,
                Err(Error::StashMutationRefused {
                    reason: StashMutationRefusal::UntrackedFilesAlreadyTracked { paths },
                    ..
                }) if paths == &[UNTRACKED_FILE.to_owned()]
            ),
            "{popped:?}"
        );
        assert_eq!(entries.len(), 1);
        let after = held(&file);
        assert_eq!(after, before);
    }
}

const NO_IDENTITY_CASE: &str = "GITVANE_STASH_WITHOUT_IDENTITY";

#[test]
fn a_stash_without_a_configured_identity_is_saved_as_git_saves_it() {
    if std::env::var_os(NO_IDENTITY_CASE).is_none() {
        let home = tempfile::tempdir().unwrap();
        let output = test_support::test_process(&test_support::this_test())
            .env(NO_IDENTITY_CASE, "1")
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path())
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    let author = test_support::signature("Ada", "ada@example.test");
    test_support::commit_path(&repository, "tracked.txt", "one\n", "base", &author);
    std::fs::write(root.path().join("tracked.txt"), "two\n").unwrap();

    let request = save_request();
    let entry = git_engine::save_stash(root.path().to_str().unwrap(), &request).unwrap();

    let saved = repository.revparse_single(&entry.oid).unwrap().peel_to_commit().unwrap();
    for signature in [saved.author(), saved.committer()] {
        assert_eq!(signature.name().unwrap(), "git stash");
        assert_eq!(signature.email().unwrap(), "git@stash");
    }
}

fn disk(fixture: &Fixture, path: &str) -> String {
    std::fs::read_to_string(fixture.directory.path().join(path)).unwrap()
}

fn staged(fixture: &Fixture, path: &str) -> String {
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    let id = index.get_path(Path::new(path), 0).unwrap().id;
    String::from_utf8(fixture.repository.find_blob(id).unwrap().content().to_vec()).unwrap()
}

fn saved_in(commit: &git2::Commit<'_>, repository: &Repository, path: &str) -> Option<String> {
    let entry = commit.tree().unwrap().get_path(Path::new(path)).ok()?;
    let blob = repository.find_blob(entry.id()).unwrap();
    Some(String::from_utf8(blob.content().to_vec()).unwrap())
}

fn edited_fixture() -> Fixture {
    let fixture = Fixture::new();
    for path in ["staged", "unstaged", "partly", "other-staged", "other-unstaged"] {
        test_support::write_and_stage(&fixture.repository, path, "base\n");
    }
    commit(&fixture.repository, "files");
    test_support::write_and_stage(&fixture.repository, "staged", "staged\n");
    write_file(fixture.directory.path(), "unstaged", "unstaged\n");
    test_support::write_and_stage(&fixture.repository, "partly", "index\n");
    write_file(fixture.directory.path(), "partly", "worktree\n");
    test_support::write_and_stage(&fixture.repository, "other-staged", "kept\n");
    write_file(fixture.directory.path(), "other-unstaged", "kept too\n");
    write_file(fixture.directory.path(), "new", "new\n");
    write_file(fixture.directory.path(), "other-new", "left\n");
    fixture
}

fn paths_request(paths: &[&str], include_untracked: bool) -> StashSaveRequest {
    let paths = paths.iter().map(|path| (*path).to_owned()).collect();
    StashSaveRequest { include_untracked, paths, ..save_request() }
}

#[test]
fn saving_paths_stashes_both_sides_of_them_and_leaves_every_other_file() {
    let fixture = edited_fixture();

    let request = paths_request(&["staged", "unstaged", "partly", "new"], true);
    let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();

    for path in ["staged", "unstaged", "partly"] {
        assert_eq!(disk(&fixture, path), "base\n", "{path}");
        assert_eq!(staged(&fixture, path), "base\n", "{path}");
    }
    assert!(!fixture.directory.path().join("new").exists());
    assert_eq!(staged(&fixture, "other-staged"), "kept\n");
    assert_eq!(disk(&fixture, "other-staged"), "kept\n");
    assert_eq!(staged(&fixture, "other-unstaged"), "base\n");
    assert_eq!(disk(&fixture, "other-unstaged"), "kept too\n");
    assert_eq!(disk(&fixture, "other-new"), "left\n");

    let repository = &fixture.repository;
    let stash = repository.find_commit(git2::Oid::from_str(&entry.oid).unwrap()).unwrap();
    let index = stash.parent(1).unwrap();
    let untracked = stash.parent(2).unwrap();
    assert_eq!(saved_in(&index, repository, "staged").unwrap(), "staged\n");
    assert_eq!(saved_in(&index, repository, "partly").unwrap(), "index\n");
    assert_eq!(saved_in(&stash, repository, "partly").unwrap(), "worktree\n");
    assert_eq!(saved_in(&stash, repository, "unstaged").unwrap(), "unstaged\n");
    assert_eq!(saved_in(&stash, repository, "other-staged").unwrap(), "base\n");
    assert_eq!(saved_in(&stash, repository, "other-unstaged").unwrap(), "base\n");
    assert_eq!(saved_in(&untracked, repository, "new").unwrap(), "new\n");
    assert_eq!(saved_in(&untracked, repository, "other-new"), None);
}

#[test]
fn saving_paths_refuses_an_untracked_file_without_consent_and_half_a_rename() {
    let fixture = edited_fixture();
    let root = fixture.directory.path();
    std::fs::rename(root.join(README_FILE), root.join("renamed")).unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    index.remove_path(Path::new(README_FILE)).unwrap();
    index.add_path(Path::new("renamed")).unwrap();
    index.write().unwrap();
    let save =
        |request: &StashSaveRequest| git_engine::save_stash(&fixture.path_argument(), request);

    assert!(matches!(
        save(&paths_request(&["new"], false)),
        Err(Error::StashMutationRefused {
            reason: StashMutationRefusal::UntrackedNotIncluded { .. },
            ..
        })
    ));
    assert!(matches!(
        save(&paths_request(&["renamed"], false)),
        Err(Error::StashMutationRefused {
            reason: StashMutationRefusal::PathsNotSeparable { .. },
            ..
        })
    ));
    assert_eq!(disk(&fixture, "new"), "new\n");
    assert!(git_engine::list_stashes(&fixture.path_argument()).unwrap().entries.is_empty());
}

fn stash_beside_staged_work() -> (Fixture, StashPopRequest) {
    let fixture = Fixture::new();
    for path in ["stashed", "other", "gone"] {
        test_support::write_and_stage(&fixture.repository, path, "base\n");
    }
    commit(&fixture.repository, "files");
    write_file(fixture.directory.path(), "stashed", "changed\n");
    test_support::write_and_stage(&fixture.repository, "added", "added\n");
    write_file(fixture.directory.path(), "loose", "loose\n");
    let request = StashSaveRequest { include_untracked: true, ..save_request() };
    let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();
    fixture.repository.index().unwrap().read(true).unwrap();
    let pop = StashPopRequest { index: 0, oid: entry.oid, reinstate_index: false };
    (fixture, pop)
}

fn pop(fixture: &Fixture, request: &StashPopRequest) -> Result<shared_types::StashListing, Error> {
    git_engine::pop_stash(
        &fixture.path_argument(),
        request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

#[test]
fn pop_beside_other_staged_files_keeps_them_staged() {
    let (fixture, request) = stash_beside_staged_work();
    test_support::write_and_stage(&fixture.repository, "other", "kept\n");
    write_file(fixture.directory.path(), "other", "kept and edited\n");
    test_support::write_and_stage(&fixture.repository, "own", "own\n");
    std::fs::remove_file(fixture.directory.path().join("gone")).unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    index.remove_path(Path::new("gone")).unwrap();
    index.write().unwrap();

    let listing = pop(&fixture, &request).unwrap();

    assert!(listing.entries.is_empty());
    assert_eq!(disk(&fixture, "stashed"), "changed\n");
    assert_eq!(disk(&fixture, "added"), "added\n");
    assert_eq!(disk(&fixture, "loose"), "loose\n");
    assert_eq!(staged(&fixture, "stashed"), "base\n");
    assert_eq!(staged(&fixture, "added"), "added\n");
    assert_eq!(staged(&fixture, "other"), "kept\n");
    assert_eq!(disk(&fixture, "other"), "kept and edited\n");
    assert_eq!(staged(&fixture, "own"), "own\n");
    assert!(!fixture.directory.path().join("gone").exists());
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("gone"), 0).is_none());
}

#[test]
fn pop_refuses_a_staged_or_partly_staged_stashed_file_and_keeps_the_stash() {
    for worktree in ["mine\n", "mine and more\n"] {
        let (fixture, request) = stash_beside_staged_work();
        test_support::write_and_stage(&fixture.repository, "stashed", "mine\n");
        write_file(fixture.directory.path(), "stashed", worktree);

        let error = pop(&fixture, &request).unwrap_err();

        assert!(matches!(
            error,
            Error::StashMutationRefused {
                reason: StashMutationRefusal::LocalChangesWouldBeOverwritten { ref paths },
                ..
            } if paths == &["stashed"]
        ));
        assert_eq!(disk(&fixture, "stashed"), worktree);
        assert_eq!(staged(&fixture, "stashed"), "mine\n");
        assert!(!fixture.directory.path().join("added").exists());
        assert!(!fixture.directory.path().join("loose").exists());
        let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
        assert_eq!(listing.entries.len(), 1);
    }
}

#[test]
fn saving_leaves_a_file_that_changed_meanwhile_and_names_it() {
    // The second clean under the lock is the one that saves, after a.txt.
    const LATE_CLEAN: &str = "cat; if [ -e .git/index.lock ]; then echo >> .git/cleans; \
         if [ \"$(grep -c '' .git/cleans)\" = 2 ]; then echo later > a.txt; \
         git add -- b.txt 2>/dev/null || touch .git/refused; fi; fi";
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    write_file(root, ".gitattributes", "z.dat filter=late\n");
    for path in ["a.txt", "b.txt", "z.dat"] {
        write_file(root, path, "base\n");
    }
    test_support::git(root, &["add", "--", ".gitattributes", "a.txt", "b.txt", "z.dat"]);
    commit(&fixture.repository, "files");
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.late.clean", LATE_CLEAN).unwrap();
    for path in ["a.txt", "b.txt", "z.dat"] {
        write_file(root, path, "mine\n");
    }

    let error = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap_err();

    assert!(
        matches!(
            &error,
            Error::StashMutationRefused {
                reason: StashMutationRefusal::FilesChangedWhileSaved { paths, .. },
                ..
            } if *paths == ["a.txt"]
        ),
        "{error:?}"
    );
    assert_eq!(disk(&fixture, "a.txt"), "later\n");
    assert_eq!(disk(&fixture, "b.txt"), "base\n");
    assert_eq!(disk(&fixture, "z.dat"), "base\n");
    assert!(root.join(".git/refused").exists(), "staging during the save must be refused");
    let listing = git_engine::list_stashes(&fixture.path_argument()).unwrap();
    let oid = git2::Oid::from_str(&listing.entries[0].oid).unwrap();
    let stash = fixture.repository.find_commit(oid).unwrap();
    assert_eq!(saved_in(&stash, &fixture.repository, "a.txt").unwrap(), "mine\n");
}

#[test]
fn saving_a_folder_leaves_absent_sparse_files_alone() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    std::fs::create_dir(root.join("folder")).unwrap();
    for path in ["folder/kept", "folder/sparse"] {
        write_file(root, path, "base\n");
        test_support::git(root, &["add", "--", path]);
    }
    commit(&fixture.repository, "files");
    test_support::git(root, &["update-index", "--skip-worktree", "folder/sparse"]);
    std::fs::remove_file(root.join("folder/sparse")).unwrap();
    write_file(root, "folder/kept", "mine\n");

    let request = paths_request(&["folder"], false);
    let entry = git_engine::save_stash(&fixture.path_argument(), &request).unwrap();

    assert!(!root.join("folder/sparse").exists());
    assert_eq!(disk(&fixture, "folder/kept"), "base\n");
    let oid = git2::Oid::from_str(&entry.oid).unwrap();
    let stash = fixture.repository.find_commit(oid).unwrap();
    assert_eq!(saved_in(&stash, &fixture.repository, "folder/sparse").unwrap(), "base\n");
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    let sparse = index.get_path(Path::new("folder/sparse"), 0).unwrap();
    let skip = git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
    assert_ne!(sparse.flags_extended & skip, 0);
}

#[test]
fn saving_keeps_a_case_only_rename_in_both_directions() {
    for (old, new) in [("note.txt", "NOTE.txt"), ("NOTE.txt", "note.txt")] {
        let fixture = Fixture::new();
        let root = fixture.directory.path();
        test_support::write_and_stage(&fixture.repository, old, "base\n");
        commit(&fixture.repository, "note");
        fixture.repository.config().unwrap().set_bool("core.ignorecase", true).unwrap();
        test_support::git(root, &["mv", old, new]);
        fixture.overwrite_readme(STASH_BODY);

        let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

        let oid = git2::Oid::from_str(&entry.oid).unwrap();
        let stash = fixture.repository.find_commit(oid).unwrap();
        for saved in [&stash, &stash.parent(1).unwrap()] {
            assert_eq!(saved_in(saved, &fixture.repository, new).unwrap(), "base\n", "{new}");
            assert_eq!(saved_in(saved, &fixture.repository, old), None, "{old}");
        }
        assert_eq!(disk(&fixture, old), "base\n");
        assert_eq!(staged(&fixture, old), "base\n");
    }
}

#[test]
fn saving_compares_filtered_files_before_their_attributes_are_reset() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.lower.clean", "tr '[:upper:]' '[:lower:]'").unwrap();
    test_support::write_and_stage(&fixture.repository, "data.low", "base\n");
    commit(&fixture.repository, "data");
    write_file(root, ".gitattributes", "*.low filter=lower\n");
    test_support::git(root, &["add", "--", ".gitattributes"]);
    write_file(root, "data.low", "MINE\n");

    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    assert_eq!(disk(&fixture, "data.low"), "base\n");
    assert!(!root.join(".gitattributes").exists());
    let oid = git2::Oid::from_str(&entry.oid).unwrap();
    let stash = fixture.repository.find_commit(oid).unwrap();
    assert_eq!(saved_in(&stash, &fixture.repository, "data.low").unwrap(), "mine\n");
}

// see NGG-4426
#[test]
fn saving_leaves_an_untouched_filtered_file_on_disk() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.lower.clean", "tr '[:upper:]' '[:lower:]'").unwrap();
    config.set_str("filter.lower.smudge", "tr '[:lower:]' '[:upper:]'").unwrap();
    test_support::write_and_stage(&fixture.repository, ".gitattributes", "*.low filter=lower\n");
    test_support::write_and_stage(&fixture.repository, "data.low", "mine\n");
    commit(&fixture.repository, "data");
    write_file(root, "data.low", "MINE\n");

    let error = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap_err();

    assert!(
        matches!(
            error,
            Error::StashMutationRefused { reason: StashMutationRefusal::NoLocalChanges, .. }
        ),
        "{error:?}"
    );
    assert_eq!(disk(&fixture, "data.low"), "MINE\n");
}

#[test]
fn saving_finds_nothing_in_an_only_smudged_lfs_file() {
    let fixture = Fixture::new();
    crate::common::lfs_smudged::commit_smudged(&fixture.repository, "data.bin");

    let error = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap_err();

    assert!(
        matches!(
            error,
            Error::StashMutationRefused { reason: StashMutationRefusal::NoLocalChanges, .. }
        ),
        "{error:?}"
    );
    assert_eq!(disk(&fixture, "data.bin"), crate::common::lfs_smudged::CONTENT);
}

#[cfg(target_os = "macos")]
#[test]
fn saving_takes_an_untracked_file_whose_name_is_stored_decomposed() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    fixture.repository.config().unwrap().set_bool("core.precomposeunicode", true).unwrap();
    write_file(root, "U\u{308}.txt", "mine\n");

    let entry = git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    let oid = git2::Oid::from_str(&entry.oid).unwrap();
    let stash = fixture.repository.find_commit(oid).unwrap();
    let untracked = stash.parent(2).unwrap();
    assert_eq!(saved_in(&untracked, &fixture.repository, "\u{dc}.txt").unwrap(), "mine\n");
    assert!(!root.join("\u{dc}.txt").exists());
}

#[test]
fn a_file_edited_after_it_was_written_shows_as_changed() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.late.smudge", "printf 'EDIT\\n' > a.txt; cat").unwrap();
    test_support::write_and_stage(&fixture.repository, ".gitattributes", "*.late filter=late\n");
    test_support::write_and_stage(&fixture.repository, "a.txt", "base\n");
    test_support::write_and_stage(&fixture.repository, "b.late", "base\n");
    commit(&fixture.repository, "two files");
    write_file(root, "a.txt", "mine\n");
    write_file(root, "b.late", "mine\n");

    git_engine::save_stash(&fixture.path_argument(), &save_request()).unwrap();

    assert_eq!(disk(&fixture, "a.txt"), "EDIT\n");
    let status = Repository::open(root).unwrap().status_file(Path::new("a.txt")).unwrap();
    assert!(status.contains(git2::Status::WT_MODIFIED), "{status:?}");
}

#[test]
fn clearing_a_mark_lets_the_stash_take_the_change_but_a_sparse_mark_stays() {
    let fixture = Fixture::new();
    let root = fixture.directory.path();
    let save = || git_engine::save_stash(&fixture.path_argument(), &save_request());
    let clear =
        || git_engine::clear_index_marks(&fixture.path_argument(), &[README_FILE.to_owned()]);
    let listed = || test_support::git(root, &["ls-files", "-v", README_FILE]);
    test_support::write_and_stage(&fixture.repository, UNTRACKED_FILE, UNTRACKED_BODY);
    assert!(clear().is_err());

    for flag in ["--assume-unchanged", "--skip-worktree"] {
        test_support::git(root, &["update-index", flag, README_FILE]);
        clear().unwrap();
        assert!(listed().starts_with('H'), "{flag}");
    }

    test_support::git(root, &["config", "core.sparseCheckout", "true"]);
    std::fs::create_dir_all(root.join(".git/info")).unwrap();
    std::fs::write(root.join(".git/info/sparse-checkout"), "/elsewhere\n").unwrap();
    test_support::git(root, &["update-index", "--skip-worktree", README_FILE]);
    fixture.overwrite_readme(WORKTREE_BODY);
    for error in [save().unwrap_err(), clear().unwrap_err()] {
        assert!(
            matches!(
                &error,
                Error::StashMutationRefused {
                    reason: StashMutationRefusal::MarkedFilesChanged {
                        mark: IndexMark::SparseCheckout,
                        ..
                    },
                    ..
                }
            ),
            "{error:?}"
        );
    }
    let index = Repository::open(root).unwrap().index().unwrap();
    let entry = index.get_path(Path::new(README_FILE), 0).unwrap();
    let sparse = git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
    assert_eq!(entry.flags_extended & sparse, sparse);
    assert_eq!(fixture.read_readme(), WORKTREE_BODY);
}
