use shared_errors::{
    Error, HostFailureSource, HostOperation, HostPredicate, MicroVmRefusal, MicroVmStage,
};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[path = "../src/microvm/share/scan.rs"]
mod scan;

const HELD_DIRECTORY: &str = "held";
const NESTED_DIRECTORY: &str = "nested";
const OUTSIDE_FILE: &str = "outside";
const HARDLINK_FILE: &str = "linked";
const REPLACEMENT_FILE: &str = "replacement";
const MOVED_DIRECTORY: &str = "moved";
const EXPECTED_HELD_DIRECTORIES: usize = 2;

#[test]
fn swapped_path_does_not_hide_hardlink_in_held_tree() {
    let temporary = tempfile::tempdir().expect("temporary root");
    let root = temporary.path().join(HELD_DIRECTORY);
    let nested = root.join(NESTED_DIRECTORY);
    fs::create_dir_all(&nested).expect("held tree");
    let outside = temporary.path().join(OUTSIDE_FILE);
    fs::write(&outside, b"outside").expect("outside file");
    let hardlink = nested.join(HARDLINK_FILE);
    fs::hard_link(&outside, &hardlink).expect("hardlink inside held tree");
    let held = File::open(&root).expect("held root descriptor");
    let device = held.metadata().expect("held metadata").dev();

    let moved = temporary.path().join(MOVED_DIRECTORY);
    fs::rename(&root, &moved).expect("swap old root away");
    fs::create_dir(&root).expect("replacement root");
    fs::write(root.join(REPLACEMENT_FILE), b"safe").expect("replacement file");

    assert!(matches!(
        scan::scan_held_tree(&held, device, MicroVmStage::Mount),
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::Mount
                && cause.operation == HostOperation::Scan
                && cause.predicate == HostPredicate::SingleLink
                && cause.source == HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree)
    ));
    fs::remove_file(moved.join(NESTED_DIRECTORY).join(HARDLINK_FILE))
        .expect("remove held hardlink");
    let directories = scan::scan_held_tree(&held, device, MicroVmStage::Mount)
        .expect("held tree scans after hardlink removal");
    assert_eq!(directories.len(), EXPECTED_HELD_DIRECTORIES);
    assert!(directories.contains_key(Path::new(NESTED_DIRECTORY)));
}

const ENTRY: &str = "index.lock";
const NESTED: &str = "nested";

struct Fixture {
    root: TempDir,
    directory: File,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("scan fixture");
        fs::create_dir(root.path().join(NESTED)).expect("nested directory");
        fs::write(root.path().join(ENTRY), b"old index").expect("entry");
        let directory = File::open(root.path()).expect("held directory");
        Self { root, directory }
    }

    fn scan(&self) -> shared_errors::Result<BTreeMap<PathBuf, (u64, u64)>> {
        let device = self.directory.metadata().expect("directory identity").dev();
        scan::scan_held_tree(&self.directory, device, MicroVmStage::Mount)
    }
}

fn assert_unsafe(result: shared_errors::Result<BTreeMap<PathBuf, (u64, u64)>>) {
    assert!(matches!(
        result,
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::Mount
                && cause.operation == HostOperation::Scan
                && cause.source == HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree)
    ));
}

#[test]
fn persistent_external_hardlink_is_refused() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().expect("outside directory");
    fs::hard_link(fixture.root.path().join(ENTRY), outside.path().join("external"))
        .expect("external link");
    let result = fixture.scan();
    assert_unsafe(result);
}

#[test]
fn persistent_symlink_is_refused() {
    let fixture = Fixture::new();
    let entry = fixture.root.path().join(ENTRY);
    fs::remove_file(&entry).expect("remove entry");
    symlink(fixture.root.path().join(NESTED), entry).expect("symlink");
    let result = fixture.scan();
    assert_unsafe(result);
}
