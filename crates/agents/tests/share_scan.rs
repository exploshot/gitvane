use shared_errors::{
    Error, HostFailureCause, HostFailureSource, HostFileType, HostOperation, HostPredicate,
    MicroVmRefusal, MicroVmStage,
};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt;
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
const EXPECTED_REPEATED_DIRECTORIES: usize = 3;

#[test]
fn guest_git_merge_preparation_remains_scannable_before_cleanup() {
    let temporary = tempfile::tempdir().expect("guest merge fixture");
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let prepared = std::process::Command::new("python3")
        .arg("-B")
        .arg("-c")
        .arg(concat!(
            "import sys; from pathlib import Path; ",
            "sys.path.insert(0, sys.argv[1]); ",
            "from test_guest_setup_overlay import staged_guest_git_fixture; ",
            "staged_guest_git_fixture(Path(sys.argv[2]))"
        ))
        .arg(repository.join("tools/ci/tests"))
        .arg(temporary.path())
        .output()
        .expect("run actual guest merge copy helper");
    assert!(prepared.status.success(), "{}", String::from_utf8_lossy(&prepared.stderr));
    let root = temporary.path().join("worktree");
    let staged = Path::new(".gitvane-agent-merge-123-1/next/.gitvane-guest-git");
    assert!(root.join(staged).join("objects/aa/object").is_file());
    let held = File::open(&root).expect("held worktree");
    let device = held.metadata().expect("worktree identity").dev();
    let directories = scan::scan_held_tree(&held, device, MicroVmStage::Mount)
        .expect("guest merge preparation must pass the live share check");
    assert!(directories.len() >= 2);
    assert!(directories.contains_key(&staged.join("objects/aa")));
    assert!(directories.contains_key(Path::new(".gitvane-guest-git/objects/aa")));
}

#[test]
fn repeated_scan_reads_complete_held_tree() {
    let temporary = tempfile::tempdir().expect("temporary root");
    let root = temporary.path().join(HELD_DIRECTORY);
    let nested = root.join(NESTED_DIRECTORY);
    let deeper = nested.join(MOVED_DIRECTORY);
    fs::create_dir_all(&deeper).expect("held tree");
    fs::write(deeper.join(REPLACEMENT_FILE), b"safe").expect("nested file");
    let held = File::open(&root).expect("held root descriptor");
    let device = held.metadata().expect("held metadata").dev();

    let first =
        scan::scan_held_tree(&held, device, MicroVmStage::Preflight).expect("first complete scan");
    let second =
        scan::scan_held_tree(&held, device, MicroVmStage::Mount).expect("second complete scan");
    assert_eq!(first.len(), EXPECTED_REPEATED_DIRECTORIES);
    assert_eq!(second.len(), EXPECTED_REPEATED_DIRECTORIES);
    assert!(first.contains_key(Path::new(NESTED_DIRECTORY)));
    assert!(first.contains_key(&Path::new(NESTED_DIRECTORY).join(MOVED_DIRECTORY)));
    assert_eq!(first, second);
}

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
const NEW_DIRECTORY: &str = "after-race";
const EXPECTED_SCAN_ATTEMPTS: usize = 3;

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

    fn scan(
        &self,
        hook: impl FnMut(&File, &OsStr),
    ) -> shared_errors::Result<BTreeMap<PathBuf, (u64, u64)>> {
        let device = self.directory.metadata().expect("directory identity").dev();
        scan::scan_with_interleaving(&self.directory, device, MicroVmStage::Mount, hook)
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
fn removed_lockfile_restarts_the_complete_scan() {
    let fixture = Fixture::new();
    let mut removed = false;
    let directories = fixture
        .scan(|_, name| {
            if name == ENTRY && !removed {
                fs::remove_file(fixture.root.path().join(ENTRY)).expect("release lockfile");
                fs::create_dir(fixture.root.path().join(NEW_DIRECTORY)).expect("new directory");
                removed = true;
            }
        })
        .expect("rescan after unlink");
    assert!(removed);
    assert!(directories.len() >= 2);
    assert!(directories.contains_key(&PathBuf::from(NESTED)));
    assert!(directories.contains_key(&PathBuf::from(NEW_DIRECTORY)));
}

#[test]
fn atomically_replaced_index_restarts_the_complete_scan() {
    let fixture = Fixture::new();
    let mut visits = 0;
    let directories = fixture
        .scan(|_, name| {
            if name == ENTRY {
                visits += 1;
                if visits == 1 {
                    let replacement = fixture.root.path().join("replacement");
                    fs::write(&replacement, b"new index").expect("replacement");
                    fs::rename(replacement, fixture.root.path().join(ENTRY)).expect("publish");
                }
            }
        })
        .expect("rescan after rename");
    assert_eq!(visits, 2);
    assert!(directories.len() >= 2);
    assert!(directories.contains_key(&PathBuf::from(NESTED)));
    assert_eq!(fs::read(fixture.root.path().join(ENTRY)).expect("new index"), b"new index");
}

#[test]
fn transient_git_object_link_restarts_until_single_link() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().expect("outside directory");
    let temporary = outside.path().join("temporary-object");
    fs::hard_link(fixture.root.path().join(ENTRY), &temporary).expect("publish object link");
    let mut visits = 0;
    let directories = fixture
        .scan(|_, name| {
            if name == ENTRY {
                visits += 1;
                if visits == 1 {
                    fs::remove_file(&temporary).expect("unlink temporary object");
                }
            }
        })
        .expect("rescan after object publication");
    assert_eq!(visits, 2);
    assert!(directories.len() >= 2);
    assert!(directories.contains_key(&PathBuf::from(NESTED)));
}

#[test]
fn persistent_external_hardlink_is_refused_after_bounded_scans() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().expect("outside directory");
    fs::hard_link(fixture.root.path().join(ENTRY), outside.path().join("external"))
        .expect("external link");
    let mut visits = 0;
    let result = fixture.scan(|_, name| {
        if name == ENTRY {
            visits += 1;
        }
    });
    assert_eq!(visits, EXPECTED_SCAN_ATTEMPTS);
    assert_unsafe(result);
}

#[test]
fn persistent_symlink_is_refused_without_retry() {
    let fixture = Fixture::new();
    let entry = fixture.root.path().join(ENTRY);
    fs::remove_file(&entry).expect("remove entry");
    symlink(fixture.root.path().join(NESTED), entry).expect("symlink");
    let mut visits = 0;
    let result = fixture.scan(|_, name| {
        if name == ENTRY {
            visits += 1;
        }
    });
    assert_eq!(visits, 1);
    assert_unsafe(result);
}

#[test]
fn symlink_replacing_a_regular_file_is_refused_without_retry() {
    let fixture = Fixture::new();
    let mut visits = 0;
    let result = fixture.scan(|_, name| {
        if name == ENTRY {
            visits += 1;
            let entry = fixture.root.path().join(ENTRY);
            fs::remove_file(&entry).expect("remove entry");
            symlink(fixture.root.path().join(NESTED), entry).expect("substitute symlink");
        }
    });
    assert_eq!(visits, 1);
    assert_unsafe(result);
}

#[test]
fn continuously_replaced_files_exhaust_the_scan_budget() {
    let fixture = Fixture::new();
    let mut visits = 0;
    let result = fixture.scan(|_, name| {
        if name == ENTRY {
            visits += 1;
            let replacement = fixture.root.path().join("replacement");
            fs::write(&replacement, b"replacement").expect("replacement");
            fs::rename(replacement, fixture.root.path().join(ENTRY)).expect("publish");
        }
    });
    assert_eq!(visits, EXPECTED_SCAN_ATTEMPTS);
    assert_unsafe(result);
}

const NON_UTF8_FILE: &[u8] = b"rejected-\xff";
const SINGLE_LINK_COUNT: u64 = 1;
const HARDLINK_COUNT: u64 = 2;

fn runtime_scan_cause(fixture: &Fixture) -> HostFailureCause {
    let device = fixture.directory.metadata().expect("held metadata").dev();
    match scan::scan_held_tree(&fixture.directory, device, MicroVmStage::ShareRevalidation) {
        Err(Error::MicroVmHostRejected { cause }) => *cause,
        result => panic!("expected detailed runtime scan rejection, received {result:?}"),
    }
}

#[test]
fn runtime_hardlink_rejection_retains_relative_bytes_and_link_metadata() {
    let fixture = Fixture::new();
    let relative = Path::new(NESTED).join(OsStr::from_bytes(NON_UTF8_FILE));
    let rejected = fixture.root.path().join(&relative);
    let outside = tempfile::tempdir().expect("outside root");
    let source = outside.path().join(OUTSIDE_FILE);
    fs::write(&source, b"outside").expect("outside file");
    fs::hard_link(&source, &rejected).expect("persistent unsafe link");
    let metadata = fs::metadata(&rejected).expect("rejected metadata");
    assert_eq!(metadata.nlink(), HARDLINK_COUNT);
    let cause = runtime_scan_cause(&fixture);
    assert_eq!(cause.operation, HostOperation::Scan);
    assert_eq!(cause.phase, MicroVmStage::ShareRevalidation);
    assert_eq!(cause.relative_path, relative.as_os_str().as_bytes());
    assert!(!cause.path_truncated);
    assert_eq!(cause.predicate, HostPredicate::SingleLink);
    assert_eq!(cause.source, HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree));
    assert_eq!(cause.os_error, None);
    let observed = cause.observed.expect("observed hardlink metadata");
    let expected = cause.expected.expect("expected single-link metadata");
    assert_eq!(observed.links, Some(HARDLINK_COUNT));
    assert_eq!(observed.file_type, Some(HostFileType::Regular));
    assert_eq!(observed.inode, Some(metadata.ino()));
    assert_eq!(observed.device, Some(metadata.dev()));
    assert_eq!(expected.links, Some(SINGLE_LINK_COUNT));
    assert_eq!(expected.file_type, Some(HostFileType::Regular));
}

#[test]
fn runtime_symlink_rejection_is_distinct_from_link_count_rejection() {
    let fixture = Fixture::new();
    let relative = Path::new(NESTED).join(HARDLINK_FILE);
    symlink(fixture.root.path().join(ENTRY), fixture.root.path().join(&relative))
        .expect("unsupported symlink");
    let cause = runtime_scan_cause(&fixture);
    assert_eq!(cause.phase, MicroVmStage::ShareRevalidation);
    assert_eq!(cause.operation, HostOperation::Scan);
    assert_eq!(cause.relative_path, relative.as_os_str().as_bytes());
    assert_eq!(cause.predicate, HostPredicate::SupportedType);
    assert_eq!(cause.expected_types, vec![HostFileType::Directory, HostFileType::Regular]);
    assert_eq!(cause.source, HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree));
    assert_eq!(cause.observed.expect("symlink metadata").file_type, Some(HostFileType::Symlink));
}
