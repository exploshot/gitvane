use std::fs::{File, FileTimes};
use std::time::{Duration, SystemTime};

use super::*;

#[cfg(unix)]
#[test]
fn restored_mtime_after_same_size_edit_does_not_prove_clean() {
    use std::os::unix::fs::MetadataExt;

    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let path = directory.path().join("tracked");
    std::fs::write(&path, b"before").unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old))
        .unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("tracked")).unwrap();
    let entry = index.get_path(Path::new("tracked"), 0).unwrap();
    let before = std::fs::metadata(&path).unwrap();
    assert_eq!(entry.dev, (before.rdev() & u64::from(u32::MAX)) as u32);
    assert!(stat_cache_matches(&entry, &before));
    let after = loop {
        std::fs::write(&path, b"change").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old))
            .unwrap();
        let after = std::fs::metadata(&path).unwrap();
        if (after.ctime(), after.ctime_nsec()) != (before.ctime(), before.ctime_nsec()) {
            break after;
        }
        std::thread::yield_now();
    };
    assert_eq!(after.len(), before.len());
    assert_eq!((after.mtime(), after.mtime_nsec()), (before.mtime(), before.mtime_nsec()));
    assert_ne!((after.ctime(), after.ctime_nsec()), (before.ctime(), before.ctime_nsec()));
    assert!(!stat_cache_matches(&entry, &after));
}

#[cfg(unix)]
#[test]
fn directory_iteration_retains_owned_handle_after_symlink_swap() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("nested")).unwrap();
    std::fs::write(root.path().join("nested/inside"), b"owned").unwrap();
    std::fs::write(outside.path().join("outside"), b"unrelated").unwrap();
    let mut resolver = Resolver::new(root.path());
    let Located::Opened(directory) = resolver.directory("nested") else {
        panic!("expected owned directory");
    };
    std::fs::rename(root.path().join("nested"), root.path().join("retained")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("nested")).unwrap();
    let mut entries = rustix::fs::Dir::read_from(&directory).unwrap();
    let mut observed = Vec::new();
    while let Some(entry) = entries.read() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_str().unwrap();
        if name != "." && name != ".." {
            observed.push(name.to_string());
        }
    }
    assert_eq!(observed, vec!["inside"]);
    assert!(matches!(resolver.directory("nested"), Located::Symlink | Located::Refused));
}
