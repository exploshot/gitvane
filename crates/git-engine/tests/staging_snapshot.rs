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
            git_engine::get_diff(self.path(), &shared_types::DiffTarget::IndexToHead).unwrap()
        } else {
            git_engine::get_diff(self.path(), &shared_types::DiffTarget::WorkdirToIndex).unwrap()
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
