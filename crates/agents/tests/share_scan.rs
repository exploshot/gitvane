use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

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
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree
        })
    ));
    fs::remove_file(moved.join(NESTED_DIRECTORY).join(HARDLINK_FILE))
        .expect("remove held hardlink");
    let directories = scan::scan_held_tree(&held, device, MicroVmStage::Mount)
        .expect("held tree scans after hardlink removal");
    assert_eq!(directories.len(), EXPECTED_HELD_DIRECTORIES);
    assert!(directories.contains_key(Path::new(NESTED_DIRECTORY)));
}
