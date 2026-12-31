use std::fs;
use std::os::unix::fs::PermissionsExt;

use shared_types::resource_trust::{unwritable_by_others_directory, unwritable_by_others_file};

fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

fn file_with_mode(directory: &std::path::Path, name: &str, mode: u32) -> std::path::PathBuf {
    let path = directory.join(name);
    fs::write(&path, b"resource").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

#[test]
fn own_read_only_file_is_accepted_and_group_or_other_writable_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let accepted = file_with_mode(root.path(), "accepted", 0o755);
    let group = file_with_mode(root.path(), "group", 0o775);
    let other = file_with_mode(root.path(), "other", 0o757);
    assert!(unwritable_by_others_file(&fs::metadata(accepted).unwrap(), effective_uid()));
    assert!(!unwritable_by_others_file(&fs::metadata(group).unwrap(), effective_uid()));
    assert!(!unwritable_by_others_file(&fs::metadata(other).unwrap(), effective_uid()));
}

#[test]
fn foreign_owned_directory_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("foreign");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let foreign = effective_uid().wrapping_add(1);
    let trusted = unwritable_by_others_directory(&fs::metadata(path).unwrap(), foreign);
    assert_eq!(trusted, rustix::process::geteuid().is_root());
}

#[test]
fn foreign_owned_file_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = file_with_mode(root.path(), "foreign", 0o755);
    let foreign = effective_uid().wrapping_add(1);
    let trusted = unwritable_by_others_file(&fs::metadata(path).unwrap(), foreign);
    if rustix::process::geteuid().is_root() {
        assert!(trusted, "root-owned files are trusted for any effective uid");
    } else {
        assert!(!trusted, "a file owned by another non-root user is refused");
    }
}

#[test]
fn effective_owner_keeps_the_single_link_rule() {
    let root = tempfile::tempdir().unwrap();
    let path = file_with_mode(root.path(), "original", 0o755);
    fs::hard_link(&path, root.path().join("alias")).unwrap();
    let trusted = unwritable_by_others_file(&fs::metadata(path).unwrap(), effective_uid());
    if rustix::process::geteuid().is_root() {
        assert!(trusted, "root-owned hard links are trusted");
    } else {
        assert!(!trusted, "a hard-linked file owned by a non-root user is refused");
    }
}

#[test]
fn directory_writable_by_group_or_other_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let accepted = root.path().join("accepted");
    let group = root.path().join("group");
    for (path, mode) in [(&accepted, 0o755), (&group, 0o775)] {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    assert!(unwritable_by_others_directory(&fs::metadata(accepted).unwrap(), effective_uid()));
    assert!(!unwritable_by_others_directory(&fs::metadata(group).unwrap(), effective_uid()));
}

#[test]
fn sticky_world_writable_directory_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let sticky = root.path().join("sticky");
    fs::create_dir(&sticky).unwrap();
    fs::set_permissions(&sticky, fs::Permissions::from_mode(0o1777)).unwrap();
    assert!(!unwritable_by_others_directory(&fs::metadata(sticky).unwrap(), effective_uid()));
}
