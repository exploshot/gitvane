use std::path::Path;
use std::time::{Duration, SystemTime};

use git2::{Repository, Signature};
use shared_errors::Error;
use shared_types::HunkSelection;

const SELECTED: &str = "selected.txt";
const TRACKED_IGNORED: &str = "target/retained.txt";
const OLD: &[u8] = b"old\n";
const NEW: &[u8] = b"new\n";
const STAT_DISTINCT_SECONDS: u64 = 2;
const EDITED: &[u8] = b"edited after the diff loaded\n";
const OPERATIONS: [Operation; 3] = [Operation::Stage, Operation::Unstage, Operation::Discard];

#[derive(Clone, Copy, Debug)]
enum Operation {
    Stage,
    Unstage,
    Discard,
}

impl Operation {
    fn apply(self, fixture: &Fixture, selection: &HunkSelection) -> Result<(), Error> {
        match self {
            Self::Stage => git_engine::stage_hunk(fixture.path(), selection),
            Self::Unstage => git_engine::unstage_hunk(fixture.path(), selection),
            Self::Discard => git_engine::discard_hunk(fixture.path(), selection),
        }
    }
}

struct Fixture {
    directory: tempfile::TempDir,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::init(directory.path()).unwrap();
        let fixture = Self { directory, repo };
        fixture.write(".gitignore", b"/target/\n/node_modules/\n*.cache\n");
        fixture.write(SELECTED, OLD);
        fixture.write("sentinel.txt", b"sentinel\xff\n");
        fixture.write(TRACKED_IGNORED, b"one\n");
        fixture.stage(".gitignore");
        fixture.stage(SELECTED);
        fixture.stage("sentinel.txt");
        fixture.stage(TRACKED_IGNORED);
        let mut index = fixture.repo.index().unwrap();
        assert_eq!(index.len(), 4, "tracked fixture population");
        let tree_id = index.write_tree().unwrap();
        let tree = fixture.repo.find_tree(tree_id).unwrap();
        let signature = Signature::now("Snapshot", "snapshot@example.test").unwrap();
        fixture.repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
        drop(tree);
        fixture.write(SELECTED, NEW);
        fixture.make_stat_distinct(SELECTED);
        fixture
    }

    fn make_stat_distinct(&self, path: &str) {
        let file =
            std::fs::OpenOptions::new().write(true).open(self.directory.path().join(path)).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(STAT_DISTINCT_SECONDS)).unwrap();
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let target = self.directory.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, bytes).unwrap();
    }

    fn stage(&self, path: &str) {
        let mut index = self.repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }

    fn selection(&self, operation: Operation) -> HunkSelection {
        let files = if matches!(operation, Operation::Unstage) {
            self.stage(SELECTED);
            git_engine::diff_index_to_head(self.path()).unwrap()
        } else {
            git_engine::diff_workdir_to_index(self.path()).unwrap()
        };
        assert!(!files.is_empty(), "diff population");
        let file = files.iter().find(|file| file.new_path.as_deref() == Some(SELECTED)).unwrap();
        assert_eq!(file.hunks.len(), 1, "selected hunk population");
        file.hunks[0].selection.clone().unwrap()
    }

    fn assert_refused(&self, operation: Operation, selection: &HunkSelection) {
        let index = std::fs::read(self.repo.path().join("index")).unwrap();
        let selected = std::fs::read(self.directory.path().join(SELECTED)).unwrap();
        let error = operation.apply(self, selection).expect_err("stale selection must fail");
        assert!(matches!(error, Error::StaleHunkSelection));
        assert_eq!(std::fs::read(self.repo.path().join("index")).unwrap(), index);
        assert_eq!(std::fs::read(self.directory.path().join(SELECTED)).unwrap(), selected);
        assert_eq!(
            std::fs::read(self.directory.path().join("sentinel.txt")).unwrap(),
            b"sentinel\xff\n"
        );
    }
}

#[test]
fn ignored_build_churn_does_not_invalidate_any_partial_operation() {
    for operation in OPERATIONS {
        let fixture = Fixture::new();
        fixture.write("target/build/deep/result.bin", b"before\xff");
        fixture.write("node_modules/package/generated.js", b"before\n");
        fixture.write("session.cache", b"before\n");
        let selection = fixture.selection(operation);
        fixture.write("target/build/deep/result.bin", b"after\xfe");
        fixture.write("target/new.bin", b"new ignored file\n");
        std::fs::remove_file(fixture.directory.path().join("node_modules/package/generated.js"))
            .unwrap();
        fixture.write("session.cache", b"after\n");
        operation.apply(&fixture, &selection).unwrap();
        let mut index = fixture.repo.index().unwrap();
        index.read(true).unwrap();
        assert_eq!(index.len(), 4, "tracked population after operation");
        let entry = index.get_path(Path::new(SELECTED), 0).unwrap();
        let expected_index = if matches!(operation, Operation::Stage) { NEW } else { OLD };
        let expected_workdir = if matches!(operation, Operation::Discard) { OLD } else { NEW };
        assert_eq!(fixture.repo.find_blob(entry.id).unwrap().content(), expected_index);
        assert_eq!(
            std::fs::read(fixture.directory.path().join(SELECTED)).unwrap(),
            expected_workdir
        );
        assert_eq!(
            std::fs::read(fixture.directory.path().join(TRACKED_IGNORED)).unwrap(),
            b"one\n"
        );
        assert_eq!(
            std::fs::read(fixture.directory.path().join("target/build/deep/result.bin")).unwrap(),
            b"after\xfe"
        );
    }
}

#[test]
fn force_added_ignored_file_bytes_invalidate_every_partial_operation() {
    for operation in OPERATIONS {
        let fixture = Fixture::new();
        assert!(fixture.repo.status_should_ignore(Path::new(TRACKED_IGNORED)).unwrap());
        let selection = fixture.selection(operation);
        fixture.write(TRACKED_IGNORED, b"two\n");
        fixture.assert_refused(operation, &selection);
    }
}

#[test]
fn ignored_path_remaining_in_head_is_bound_after_staged_deletion() {
    for operation in OPERATIONS {
        let fixture = Fixture::new();
        let mut index = fixture.repo.index().unwrap();
        index.remove_path(Path::new(TRACKED_IGNORED)).unwrap();
        index.write().unwrap();
        let selection = fixture.selection(operation);
        fixture.write(TRACKED_IGNORED, b"two\n");
        fixture.assert_refused(operation, &selection);
    }
}

#[test]
fn missing_tracked_ignored_file_has_a_stable_snapshot() {
    let fixture = Fixture::new();
    std::fs::remove_file(fixture.directory.path().join(TRACKED_IGNORED)).unwrap();
    let selection = fixture.selection(Operation::Stage);
    Operation::Stage.apply(&fixture, &selection).unwrap();
    let index = fixture.repo.index().unwrap();
    assert!(index.get_path(Path::new(TRACKED_IGNORED), 0).is_some());
    assert!(!fixture.directory.path().join(TRACKED_IGNORED).exists());
}

#[test]
fn nonignored_untracked_bytes_and_new_paths_still_invalidate_selections() {
    for operation in OPERATIONS {
        let fixture = Fixture::new();
        fixture.write("untracked/data.txt", b"one\n");
        let selection = fixture.selection(operation);
        fixture.write("untracked/data.txt", b"two\n");
        fixture.assert_refused(operation, &selection);
        let selection = fixture.selection(operation);
        fixture.write("untracked/new.txt", b"new\n");
        fixture.assert_refused(operation, &selection);
    }
}

#[cfg(unix)]
#[test]
fn tracked_directory_symlink_does_not_follow_external_files() {
    let fixture = Fixture::new();
    let external = tempfile::tempdir().unwrap();
    std::fs::write(external.path().join("retained.txt"), b"outside one\n").unwrap();
    std::fs::remove_dir_all(fixture.directory.path().join("target")).unwrap();
    std::os::unix::fs::symlink(external.path(), fixture.directory.path().join("target")).unwrap();
    let selection = fixture.selection(Operation::Stage);
    std::fs::write(external.path().join("retained.txt"), b"outside two\n").unwrap();
    Operation::Stage.apply(&fixture, &selection).unwrap();
    assert_eq!(std::fs::read(external.path().join("retained.txt")).unwrap(), b"outside two\n");
    assert!(
        std::fs::symlink_metadata(fixture.directory.path().join("target")).unwrap().is_symlink()
    );
}

#[test]
fn nested_repository_binds_worktree_changes_but_not_ignored_output_or_object_churn() {
    let fixture = Fixture::new();
    let nested_path = fixture.directory.path().join("nested");
    let nested = Repository::init(&nested_path).unwrap();
    fixture.write("nested/.gitignore", b"/target/\n");
    fixture.write("nested/file.txt", b"one\n");
    let mut nested_index = nested.index().unwrap();
    nested_index.add_path(Path::new(".gitignore")).unwrap();
    nested_index.add_path(Path::new("file.txt")).unwrap();
    nested_index.write().unwrap();
    assert_eq!(nested_index.len(), 2, "nested tracked population");
    let selection = fixture.selection(Operation::Stage);
    fixture.write("nested/target/deep/output", b"ignored output\n");
    nested.blob(b"unreferenced object\n").unwrap();
    Operation::Stage.apply(&fixture, &selection).unwrap();
    fixture.write(SELECTED, b"another\n");
    let selection = fixture.selection(Operation::Stage);
    fixture.write("nested/file.txt", b"two\n");
    fixture.assert_refused(Operation::Stage, &selection);
}

#[test]
fn ignored_tracked_gitlink_binds_the_nested_head() {
    const GITLINK_MODE: u32 = 0o160000;
    for operation in OPERATIONS {
        let fixture = Fixture::new();
        let nested_path = fixture.directory.path().join("target/subrepo");
        let nested = Repository::init(&nested_path).unwrap();
        fixture.write("target/subrepo/file.txt", b"nested\n");
        let mut nested_index = nested.index().unwrap();
        nested_index.add_path(Path::new("file.txt")).unwrap();
        nested_index.write().unwrap();
        assert_eq!(nested_index.len(), 1, "nested tracked population");
        let tree_id = nested_index.write_tree().unwrap();
        let tree = nested.find_tree(tree_id).unwrap();
        let signature = Signature::now("Snapshot", "snapshot@example.test").unwrap();
        let head =
            nested.commit(Some("HEAD"), &signature, &signature, "first", &tree, &[]).unwrap();
        let mut index = fixture.repo.index().unwrap();
        let mut gitlink = index.get_path(Path::new(SELECTED), 0).unwrap();
        gitlink.path = b"target/subrepo".to_vec();
        gitlink.mode = GITLINK_MODE;
        gitlink.id = head;
        index.add(&gitlink).unwrap();
        index.write().unwrap();
        assert_eq!(index.len(), 5, "superproject tracked population including gitlink");
        let selection = fixture.selection(operation);
        let parent = nested.find_commit(head).unwrap();
        nested.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
        fixture.assert_refused(operation, &selection);
    }
}

#[test]
fn nested_ignore_cannot_hide_superproject_tracked_descendants() {
    for operation in OPERATIONS {
        let fixture = Fixture::new();
        fixture.write("overlap/file.txt", b"one\n");
        fixture.stage("overlap/file.txt");
        let nested = Repository::init(fixture.directory.path().join("overlap")).unwrap();
        fixture.write("overlap/.gitignore", b"*\n");
        assert!(nested.status_should_ignore(Path::new("file.txt")).unwrap());
        assert!(nested.index().unwrap().is_empty());
        let index = fixture.repo.index().unwrap();
        assert_eq!(index.len(), 5, "superproject tracked population");
        assert!(index.get_path(Path::new("overlap/file.txt"), 0).is_some());
        let selection = fixture.selection(operation);
        fixture.write("overlap/file.txt", b"two\n");
        fixture.assert_refused(operation, &selection);
    }
}

#[test]
fn file_edited_between_diff_load_and_stage_is_stale_then_stages_from_a_fresh_diff() {
    for operation in [Operation::Stage, Operation::Discard] {
        let fixture = Fixture::new();
        let stale = fixture.selection(operation);
        fixture.write(SELECTED, EDITED);
        fixture.assert_refused(operation, &stale);
        let fresh = fixture.selection(operation);
        assert_ne!(fresh.id, stale.id);
        operation.apply(&fixture, &fresh).unwrap();
        let mut index = fixture.repo.index().unwrap();
        index.read(true).unwrap();
        let entry = index.get_path(Path::new(SELECTED), 0).unwrap();
        let blob = fixture.repo.find_blob(entry.id).unwrap();
        let expected: &[u8] = if matches!(operation, Operation::Stage) { EDITED } else { OLD };
        assert_eq!(blob.content(), expected);
    }
}
