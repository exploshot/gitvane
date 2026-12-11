use std::fs::{File, FileTimes};
use std::io::Seek;
use std::time::{Duration, SystemTime};

use super::*;

const BOUNDED_TREE_ENTRY_LIMIT: usize = 2;
const CALLBACK_FAILURE: &str = "callback failed";

#[test]
fn bounded_tree_walk_collects_entries_and_propagates_callback_errors() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let blob = repository.blob(b"content").unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert("tracked", blob, REGULAR_FILE_MODE as i32).unwrap();
    let tree_id = builder.write().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let mut visited = Vec::new();
    let complete = super::super::metadata::walk_bounded_tree(
        &repository,
        &tree,
        BOUNDED_TREE_ENTRY_LIMIT,
        super::super::metadata::TreeDepthPolicy::Skip,
        &|| Ok(()),
        || false,
        |root, entry| {
            visited.push(format!("{root}{}", String::from_utf8_lossy(entry.name_bytes())));
            Ok(TreeWalkResult::Ok)
        },
    )
    .unwrap();
    assert!(complete);
    assert!(!visited.is_empty());
    assert_eq!(visited, vec!["tracked".to_string()]);

    let result = super::super::metadata::walk_bounded_tree(
        &repository,
        &tree,
        BOUNDED_TREE_ENTRY_LIMIT,
        super::super::metadata::TreeDepthPolicy::Skip,
        &|| Ok(()),
        || false,
        |_, _| Err(Error::Validation { reason: CALLBACK_FAILURE.to_string() }),
    );
    assert!(matches!(result, Err(Error::Validation { reason }) if reason == CALLBACK_FAILURE));
}

#[test]
fn growing_candidate_consumes_actual_remaining_budget_before_next_file() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first");
    let second = directory.path().join("second");
    std::fs::write(&first, b"x").unwrap();
    std::fs::write(&second, b"y").unwrap();
    let file = File::open(&first).unwrap();
    let mut first_cursor = file.try_clone().unwrap();
    let following = File::open(&second).unwrap();
    let mut second_cursor = following.try_clone().unwrap();
    let candidates = vec![
        Candidate { file, oid: Oid::hash_object(ObjectType::Blob, b"x").unwrap(), size: 1 },
        Candidate {
            file: following,
            oid: Oid::hash_object(ObjectType::Blob, b"y").unwrap(),
            size: 1,
        },
    ];
    std::fs::write(&first, b"expanded after metadata capture").unwrap();
    let mut scan = Scan::new();
    scan.content_budget = 4;
    resolve_candidates(candidates, false, &mut scan, &|| Ok(())).unwrap();
    assert_eq!(scan.content_budget, 0);
    assert_eq!(first_cursor.stream_position().unwrap(), 5);
    assert_eq!(second_cursor.stream_position().unwrap(), 0);
    assert_eq!(
        scan.finish(),
        SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::ContentBudgetExhausted }
    );
}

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
    std::thread::sleep(Duration::from_millis(2));
    std::fs::write(&path, b"change").unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old))
        .unwrap();
    let after = std::fs::metadata(&path).unwrap();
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

#[test]
fn ignore_pattern_and_byte_budget_have_distinct_outcomes() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".gitignore"), b"build/\n").unwrap();
    let mut resolver = Resolver::new(root.path());
    let mut scan = Scan::new();
    assert!(
        !empty_ignore_file(&mut resolver, ".gitignore", "rules", &mut scan, &|| Ok(())).unwrap()
    );
    scan.note(SubmoduleDirtyUnknown::UnsupportedIgnoreRules);
    assert_eq!(
        scan.finish(),
        SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::UnsupportedIgnoreRules }
    );

    std::fs::write(root.path().join(".gitignore"), vec![b'#'; 65_537]).unwrap();
    let mut scan = Scan::new();
    assert!(
        !empty_ignore_file(&mut resolver, ".gitignore", "rules", &mut scan, &|| Ok(())).unwrap()
    );
    assert_eq!(
        scan.finish(),
        SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::IgnoreBudgetExhausted }
    );
}
