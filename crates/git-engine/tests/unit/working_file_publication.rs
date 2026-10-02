use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use git2::Repository;
use shared_errors::Error;
use shared_types::{WorkingFileRead, WorkingFileSaveRequest};

use super::platform::{PublicationPoint, write_with_checkpoint};
use super::{read_working_file, scope_digest};

const ORIGINAL: &str = "original working text\n";
const EDITED: &str = "submitted replacement\n";
const EXTERNAL: &str = "external writer owns this\n";
const RELATIVE: &str = "dir/file.txt";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    root: PathBuf,
    index: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir()
            .join(format!("gitvane-publication-{}-{sequence}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        let root = base.join("repo");
        let repo = Repository::init(&root).unwrap();
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join(RELATIVE), ORIGINAL).unwrap();
        std::fs::write(root.join("neighbor.txt"), ORIGINAL).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(RELATIVE)).unwrap();
        index.add_path(Path::new("neighbor.txt")).unwrap();
        index.write().unwrap();
        let index = std::fs::read(root.join(".git/index")).unwrap();
        Self { base, root: root.canonicalize().unwrap(), index }
    }

    fn request(&self) -> WorkingFileSaveRequest {
        let result = read_working_file(self.root.to_str().unwrap(), RELATIVE).unwrap();
        let WorkingFileRead::Editable { content, version, .. } = result else {
            panic!("fixture must contain editable text")
        };
        assert_eq!(content, ORIGINAL);
        WorkingFileSaveRequest { path: RELATIVE.to_owned(), content: EDITED.to_owned(), version }
    }

    fn assert_unchanged_neighbors(&self) {
        assert_eq!(std::fs::read(self.root.join(".git/index")).unwrap(), self.index);
        assert_eq!(std::fs::read(self.root.join("neighbor.txt")).unwrap(), ORIGINAL.as_bytes());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn external_edit_after_fill_is_refused_by_final_validation() {
    let fixture = Fixture::new();
    let request = fixture.request();
    let scope = scope_digest(&fixture.root, Path::new(RELATIVE)).unwrap();
    let mut checkpoints = 0;
    let outcome =
        write_with_checkpoint(&fixture.root, Path::new(RELATIVE), &request, &scope, |point| {
            assert!(point == PublicationPoint::BeforeValidation);
            checkpoints += 1;
            std::fs::write(fixture.root.join(RELATIVE), EXTERNAL).unwrap();
        });
    assert_eq!(checkpoints, 1);
    assert!(matches!(outcome, Err(Error::WorkingFileStale { .. })));
    assert_eq!(std::fs::read(fixture.root.join(RELATIVE)).unwrap(), EXTERNAL.as_bytes());
    fixture.assert_unchanged_neighbors();
}

#[test]
fn moved_ancestor_after_fill_never_publishes_into_detached_directory() {
    let fixture = Fixture::new();
    let request = fixture.request();
    let scope = scope_digest(&fixture.root, Path::new(RELATIVE)).unwrap();
    let moved = fixture.base.join("outside");
    let mut checkpoints = 0;
    let outcome =
        write_with_checkpoint(&fixture.root, Path::new(RELATIVE), &request, &scope, |point| {
            assert!(point == PublicationPoint::BeforeValidation);
            checkpoints += 1;
            std::fs::rename(fixture.root.join("dir"), &moved).unwrap();
            std::fs::create_dir(fixture.root.join("dir")).unwrap();
            std::fs::write(fixture.root.join(RELATIVE), ORIGINAL).unwrap();
        });
    assert_eq!(checkpoints, 1);
    assert!(matches!(outcome, Err(Error::WorkingFileStale { .. })));
    assert_eq!(std::fs::read(moved.join("file.txt")).unwrap(), ORIGINAL.as_bytes());
    assert_eq!(std::fs::read(fixture.root.join(RELATIVE)).unwrap(), ORIGINAL.as_bytes());
    assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 1);
    fixture.assert_unchanged_neighbors();
}

#[test]
fn replacement_after_rename_reports_published_without_adopting_external_version() {
    let fixture = Fixture::new();
    let request = fixture.request();
    let scope = scope_digest(&fixture.root, Path::new(RELATIVE)).unwrap();
    let mut checkpoints = 0;
    let outcome =
        write_with_checkpoint(&fixture.root, Path::new(RELATIVE), &request, &scope, |point| {
            checkpoints += 1;
            if point == PublicationPoint::AfterRename {
                assert_eq!(std::fs::read(fixture.root.join(RELATIVE)).unwrap(), EDITED.as_bytes());
                let replacement = fixture.root.join("external.txt");
                std::fs::write(&replacement, EXTERNAL).unwrap();
                std::fs::rename(replacement, fixture.root.join(RELATIVE)).unwrap();
            }
        });
    assert_eq!(checkpoints, 2);
    assert!(matches!(outcome, Err(Error::WorkingFilePublished { .. })));
    assert_eq!(std::fs::read(fixture.root.join(RELATIVE)).unwrap(), EXTERNAL.as_bytes());
    fixture.assert_unchanged_neighbors();
}
