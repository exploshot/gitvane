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

#[test]
fn links_that_stay_inside_are_allowed_and_not_followed() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    symlink(Path::new("..").join(ENTRY), root.join(NESTED).join("file")).expect("file link");
    symlink(NESTED, root.join("folder")).expect("folder link");
    symlink("folder/file", root.join("chain")).expect("chained link");
    symlink("absent/../missing", root.join("dangling")).expect("dangling link");
    let directories = fixture.scan().expect("links inside the held tree");
    assert_eq!(
        directories.keys().map(PathBuf::as_path).collect::<Vec<_>>(),
        [Path::new(""), Path::new(NESTED)]
    );
}

#[test]
fn links_that_leave_the_held_tree_or_enter_its_git_data_are_refused() {
    let inside = Fixture::new();
    let absolute = inside.root.path().join(ENTRY);
    let cases = [
        (absolute.as_path(), HostPredicate::SupportedType, None),
        (Path::new("../outside"), HostPredicate::SupportedType, None),
        (Path::new("nested/../../outside"), HostPredicate::SupportedType, None),
        (Path::new("absent/../../outside"), HostPredicate::SupportedType, None),
        (Path::new("nested/up/.."), HostPredicate::SupportedType, None),
        (Path::new("link"), HostPredicate::SupportedType, Some(libc::ELOOP)),
        (Path::new("nested/up/.GIT/config"), HostPredicate::GitDataLink, None),
        (Path::new(".gitvane-guest-git"), HostPredicate::GitDataLink, None),
    ];
    let mut tested = 0;
    for (target, predicate, os_error) in cases {
        tested += 1;
        let fixture = Fixture::new();
        symlink("..", fixture.root.path().join(NESTED).join("up")).expect("link to the root");
        fixture.scan().expect("the first link alone stays inside");
        symlink(target, fixture.root.path().join("link")).expect("refused link");
        let Err(Error::MicroVmHostRejected { cause }) = fixture.scan() else {
            panic!("{} was accepted", target.display());
        };
        assert_eq!(cause.relative_path, b"link", "{}", target.display());
        assert_eq!(cause.predicate, predicate, "{}", target.display());
        assert_eq!(cause.os_error, os_error, "{}", target.display());
    }
    assert!(tested > 0);
}
