use crate::common;

use common::{commit_all, write_file};
use git2::Repository;
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffFileStatus, DiffTarget};
use std::cell::Cell;

const CHANGED_FILE_COUNT: usize = 851;
const FILE_BODY_BYTES: usize = 48 * 1024;
const RESULT_BUDGET_BYTES: usize = 32 * 1024 * 1024;
const FILE_LIST_BUDGET_BYTES: usize = 256 * 1024;
const LARGE_SPARSE_FILE_BYTES: u64 = 1024 * 1024 * 1024;
const CONTROL_NAME_PATHS: [&str; 3] = ["line\nbreak.txt", "tab\tname.txt", "plain.txt"];
const INITIAL_CONTENT: &str = "before\n";
const CHANGED_CONTENT: &str = "after\n";
const REFRESHED_CONTENT: &str = "after\nextra\n";
const VANISHING_FILE: &str = "vanishing.txt";
const SURVIVING_FILE: &str = "surviving.txt";
const OUTSIDE_FILE: &str = "outside.txt";
const VANISHING_PARENT: &str = "vanishing";
const NESTED_VANISHING_FILE: &str = "vanishing/changed.txt";
const IDENT_FILE: &str = "tracked.txt";
const IDENT_ORIGINAL: &str = "$Id$\nbefore\n";
const IDENT_WORKDIR: &str = "$Id: expanded $\nafter\n";
const IDENT_UNFILTERED_COUNTS: (u32, u32) = (2, 2);
const IDENT_FILTERED_COUNTS: (u32, u32) = (1, 1);

#[test]
fn listing_a_large_unreadable_workdir_file_uses_metadata() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "large.txt", "base\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("large.txt")).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    let file_path = directory.path().join("large.txt");
    let file = std::fs::OpenOptions::new().write(true).open(&file_path).expect("open sparse file");
    file.set_len(LARGE_SPARSE_FILE_BYTES).expect("grow sparse file");
    drop(file);
    std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o000))
        .expect("deny file reads");
    let path = directory.path().to_str().expect("UTF-8 path");
    let listed = git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex)
        .expect("list without reading file content");
    assert_eq!(listed.len(), 1);
    assert!(listed[0].identity.is_some());
    std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o600))
        .expect("restore file permissions");
}

#[test]
fn summary_identity_tracks_effective_diff_attribute_and_driver_binary_setting() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "tracked.txt", "before\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("tracked.txt")).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    write_file(directory.path(), "tracked.txt", "after\n");
    let path = directory.path().to_str().expect("UTF-8 path");
    let identity = || {
        let listed = git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex)
            .expect("list changed file");
        assert!(!listed.is_empty());
        let tracked: Vec<_> =
            listed.iter().filter(|file| file.new_path.as_deref() == Some(IDENT_FILE)).collect();
        assert_eq!(tracked.len(), 1);
        tracked[0].identity.clone().expect("file identity")
    };
    let plain = identity();
    write_file(directory.path(), ".gitattributes", "tracked.txt diff=custom\n");
    let attributed = identity();
    assert_ne!(plain, attributed);
    repo.config()
        .expect("repository config")
        .set_bool("diff.custom.binary", true)
        .expect("binary driver");
    let binary = identity();
    assert_ne!(attributed, binary);
    repo.config()
        .expect("repository config")
        .set_bool("diff.custom.binary", false)
        .expect("text driver");
    let text = identity();
    assert_ne!(binary, text);
}

#[test]
fn summary_identity_tracks_content_attributes_and_core_settings() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "tracked.txt", "before\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("tracked.txt")).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    write_file(directory.path(), "tracked.txt", "after\n");
    repo.config().expect("config").set_str("core.autocrlf", "false").expect("baseline autocrlf");
    repo.config().expect("config").set_str("core.eol", "lf").expect("baseline eol");
    let path = directory.path().to_str().expect("UTF-8 path");
    let identity = || {
        let files = git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex)
            .expect("list changed file");
        assert!(!files.is_empty());
        files
            .iter()
            .find(|file| file.new_path.as_deref() == Some("tracked.txt"))
            .expect("tracked file")
            .identity
            .clone()
            .expect("file identity")
    };
    let plain = identity();
    for attributes in [
        "tracked.txt text\n",
        "tracked.txt eol=lf\n",
        "tracked.txt crlf\n",
        "tracked.txt -diff\n",
        "tracked.txt binary\n",
        "tracked.txt filter=custom\n",
    ] {
        write_file(directory.path(), ".gitattributes", attributes);
        assert_ne!(identity(), plain, "{attributes}");
    }
    write_file(directory.path(), ".gitattributes", "tracked.txt filter=custom\n");
    let unconfigured_filter = identity();
    repo.config().expect("config").set_str("filter.custom.clean", "cat").expect("clean filter");
    assert_ne!(identity(), unconfigured_filter);
    let configured_filter = identity();
    repo.config()
        .expect("config")
        .set_bool("filter.custom.required", true)
        .expect("required filter");
    assert_ne!(identity(), configured_filter);
    write_file(directory.path(), ".gitattributes", "");
    assert_eq!(identity(), plain);
    repo.config().expect("config").set_str("core.autocrlf", "true").expect("autocrlf");
    assert_ne!(identity(), plain);
    repo.config().expect("config").set_str("core.autocrlf", "false").expect("reset autocrlf");
    repo.config().expect("config").set_str("core.eol", "crlf").expect("core eol");
    assert_ne!(identity(), plain);
}

#[test]
fn non_utf8_workdir_path_lists_raw_path_and_content_identity() {
    use std::os::unix::ffi::OsStrExt;

    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let raw_path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"non-utf8-\xff.txt"));
    std::fs::write(directory.path().join(raw_path), b"before\n").expect("original file");
    let mut index = repo.index().expect("index");
    index.add_path(raw_path).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    std::fs::write(directory.path().join(raw_path), b"after\n").expect("changed file");
    let path = directory.path().to_str().expect("UTF-8 path");
    let files = git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex)
        .expect("list non-UTF-8 path");
    assert_eq!(files.len(), 1);
    let raw_identity = format!(
        "git-raw-path:{}",
        raw_path
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    assert_eq!(files[0].new_path.as_deref(), Some(raw_identity.as_str()));
    assert!(files[0].identity.is_some());
}

#[test]
fn summary_identity_changes_when_workdir_content_changes_at_the_same_path() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "same.txt", "base\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("same.txt")).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    write_file(directory.path(), "same.txt", "first\n");
    let path = directory.path().to_str().expect("UTF-8 path");
    let before =
        git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex).expect("first list");
    assert_eq!(before.len(), 1);
    write_file(directory.path(), "same.txt", "second\n");
    let after =
        git_engine::list_diff_files(path, &DiffTarget::WorkdirToIndex).expect("second list");
    assert_eq!(after.len(), 1);
    assert_eq!(before[0].new_path, after[0].new_path);
    assert!(before[0].identity.is_some());
    assert!(after[0].identity.is_some());
    assert_ne!(before[0].identity, after[0].identity);
}

#[test]
fn summary_identity_changes_when_staged_content_changes_at_the_same_path() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "same.txt", "base\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("same.txt")).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    write_file(directory.path(), "same.txt", "first\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("same.txt")).expect("stage first edit");
    index.write().expect("write index");
    let path = directory.path().to_str().expect("UTF-8 path");
    let before = git_engine::list_diff_files(path, &DiffTarget::IndexToHead).expect("first list");
    assert_eq!(before.len(), 1);
    write_file(directory.path(), "same.txt", "second\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("same.txt")).expect("stage second edit");
    index.write().expect("write index");
    let after = git_engine::list_diff_files(path, &DiffTarget::IndexToHead).expect("second list");
    assert_eq!(after.len(), 1);
    assert_eq!(before[0].new_path, after[0].new_path);
    assert!(before[0].identity.is_some());
    assert!(after[0].identity.is_some());
    assert_ne!(before[0].identity, after[0].identity);
}
#[derive(Clone, Copy)]
enum Replacement {
    Directory,
    OutsideSymlink,
}

fn assert_replaced_file_does_not_reject_list(replacement: Replacement) {
    let directory = tempfile::tempdir().expect("temporary repository directory");
    let outside = tempfile::tempdir().expect("temporary outside directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, INITIAL_CONTENT);
    }
    let mut index = repo.index().expect("index");
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        index.add_path(std::path::Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, CHANGED_CONTENT);
    }
    let outside_file = outside.path().join(OUTSIDE_FILE);
    std::fs::write(&outside_file, CHANGED_CONTENT).expect("outside file");

    let repo_path = directory.path().to_str().expect("UTF-8 repository path");
    let before = git_engine::list_diff_files(repo_path, &DiffTarget::WorkdirToIndex)
        .expect("list files before replacement");
    assert_eq!(before.len(), 2);
    let checkpoints = Cell::new(0usize);
    let files = git_engine::list_diff_files_filtered_with_checkpoint(
        repo_path,
        &DiffTarget::WorkdirToIndex,
        false,
        &|| {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 1 {
                let replaced = directory.path().join(VANISHING_FILE);
                std::fs::remove_file(&replaced).expect("remove changed file");
                match replacement {
                    Replacement::Directory => {
                        std::fs::create_dir(&replaced).expect("replace file with directory");
                    }
                    Replacement::OutsideSymlink => {
                        std::os::unix::fs::symlink(&outside_file, &replaced)
                            .expect("replace file with outside symlink");
                    }
                }
            }
            Ok(())
        },
    )
    .expect("list both changed files after replacement");
    assert_eq!(files.len(), 2);
    let replaced_before = before
        .iter()
        .find(|file| file.new_path.as_deref() == Some(VANISHING_FILE))
        .expect("changed file before replacement");
    let replaced_after = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(VANISHING_FILE))
        .expect("changed file after replacement");
    assert!(replaced_after.identity.is_some());
    assert_ne!(replaced_before.identity, replaced_after.identity);
    assert!(files
        .iter()
        .any(|file| file.new_path.as_deref() == Some(SURVIVING_FILE) && file.identity.is_some()));
    assert_eq!(checkpoints.get(), files.len() + 1);
}

#[test]
fn file_replaced_by_directory_after_diff_creation_does_not_reject_other_changed_files() {
    assert_replaced_file_does_not_reject_list(Replacement::Directory);
}

#[test]
fn file_replaced_by_outside_symlink_after_diff_creation_does_not_reject_other_changed_files() {
    assert_replaced_file_does_not_reject_list(Replacement::OutsideSymlink);
}

#[derive(Clone, Copy)]
enum ParentReplacement {
    RegularFile,
    OutsideSymlink,
}

fn assert_replaced_parent_does_not_reject_list(replacement: ParentReplacement) {
    let directory = tempfile::tempdir().expect("temporary repository directory");
    let outside = tempfile::tempdir().expect("temporary outside directory");
    let repo = Repository::init(directory.path()).expect("repository");
    std::fs::create_dir(directory.path().join(VANISHING_PARENT))
        .expect("create changed file parent");
    for path in [NESTED_VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, INITIAL_CONTENT);
    }
    let mut index = repo.index().expect("index");
    for path in [NESTED_VANISHING_FILE, SURVIVING_FILE] {
        index.add_path(std::path::Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    for path in [NESTED_VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, CHANGED_CONTENT);
    }
    write_file(outside.path(), "changed.txt", CHANGED_CONTENT);

    let repo_path = directory.path().to_str().expect("UTF-8 repository path");
    let before = git_engine::list_diff_files(repo_path, &DiffTarget::WorkdirToIndex)
        .expect("list files before replacement");
    assert_eq!(before.len(), 2);
    let checkpoints = Cell::new(0usize);
    let files = git_engine::list_diff_files_filtered_with_checkpoint(
        repo_path,
        &DiffTarget::WorkdirToIndex,
        false,
        &|| {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 1 {
                let parent = directory.path().join(VANISHING_PARENT);
                std::fs::remove_file(parent.join("changed.txt")).expect("remove changed file");
                std::fs::remove_dir(&parent).expect("remove changed file parent");
                match replacement {
                    ParentReplacement::RegularFile => {
                        std::fs::write(&parent, CHANGED_CONTENT)
                            .expect("replace parent with regular file");
                    }
                    ParentReplacement::OutsideSymlink => {
                        std::os::unix::fs::symlink(outside.path(), &parent)
                            .expect("replace parent with outside symlink");
                    }
                }
            }
            Ok(())
        },
    )
    .expect("list both changed files after parent replacement");
    assert_eq!(files.len(), 2);
    let replaced_before = before
        .iter()
        .find(|file| file.new_path.as_deref() == Some(NESTED_VANISHING_FILE))
        .expect("changed file before replacement");
    let replaced_after = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(NESTED_VANISHING_FILE))
        .expect("changed file after replacement");
    assert!(replaced_after.identity.is_some());
    assert_ne!(replaced_before.identity, replaced_after.identity);
    assert!(files
        .iter()
        .any(|file| file.new_path.as_deref() == Some(SURVIVING_FILE) && file.identity.is_some()));
    assert_eq!(checkpoints.get(), files.len() + 1);
}

#[test]
fn parent_replaced_by_regular_file_after_diff_creation_keeps_other_changed_files() {
    assert_replaced_parent_does_not_reject_list(ParentReplacement::RegularFile);
}

#[test]
fn parent_replaced_by_outside_symlink_after_diff_creation_keeps_other_changed_files() {
    assert_replaced_parent_does_not_reject_list(ParentReplacement::OutsideSymlink);
}

#[test]
fn file_removed_after_diff_creation_does_not_reject_other_changed_files() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, INITIAL_CONTENT);
    }
    let mut index = repo.index().expect("index");
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        index.add_path(std::path::Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    for path in [VANISHING_FILE, SURVIVING_FILE] {
        write_file(directory.path(), path, CHANGED_CONTENT);
    }

    let checkpoints = Cell::new(0usize);
    let repo_path = directory.path().to_str().expect("UTF-8 repository path");
    let before = git_engine::list_diff_files(repo_path, &DiffTarget::WorkdirToIndex)
        .expect("list files before removal");
    assert_eq!(before.len(), 2);
    let files = git_engine::list_diff_files_filtered_with_checkpoint(
        repo_path,
        &DiffTarget::WorkdirToIndex,
        false,
        &|| {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 1 {
                std::fs::remove_file(directory.path().join(VANISHING_FILE))
                    .expect("remove file after diff creation");
            }
            Ok(())
        },
    )
    .expect("list both changed files");
    assert_eq!(files.len(), 2);
    assert!(files
        .iter()
        .any(|file| file.new_path.as_deref() == Some(VANISHING_FILE) && file.identity.is_some()));
    assert!(files
        .iter()
        .any(|file| file.new_path.as_deref() == Some(SURVIVING_FILE) && file.identity.is_some()));
    let vanished_before = before
        .iter()
        .find(|file| file.new_path.as_deref() == Some(VANISHING_FILE))
        .expect("vanishing file before removal");
    let vanished_after = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(VANISHING_FILE))
        .expect("vanishing file after removal");
    assert_ne!(vanished_before.identity, vanished_after.identity);
    assert_eq!(checkpoints.get(), files.len() + 1);
}

#[test]
fn changed_control_character_names_list_and_refresh_stats() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for path in CONTROL_NAME_PATHS {
        write_file(directory.path(), path, INITIAL_CONTENT);
    }
    let mut index = repo.index().expect("index");
    for path in CONTROL_NAME_PATHS {
        index.add_path(std::path::Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    for path in CONTROL_NAME_PATHS {
        write_file(directory.path(), path, CHANGED_CONTENT);
    }

    let repo_path = directory.path().to_str().expect("UTF-8 repository path");
    let target = DiffTarget::WorkdirToIndex;
    let before = git_engine::list_diff_files(repo_path, &target).expect("list changed files");
    assert_eq!(before.len(), CONTROL_NAME_PATHS.len());
    let paths: Vec<String> =
        before.iter().map(|file| file.new_path.clone().expect("changed path")).collect();
    for path in CONTROL_NAME_PATHS {
        assert!(before
            .iter()
            .any(|file| { file.new_path.as_deref() == Some(path) && file.identity.is_some() }));
    }
    let first_stats =
        git_engine::get_diff_file_stats(repo_path, &target, &paths).expect("initial stats");
    assert_eq!(first_stats.len(), CONTROL_NAME_PATHS.len());
    for (stat, path) in first_stats.iter().zip(&paths) {
        assert!(
            matches!(stat, DiffFileStats::Ready { path: actual, additions: 1, deletions: 1, .. } if actual == path)
        );
    }

    for changed_path in [CONTROL_NAME_PATHS[0], CONTROL_NAME_PATHS[1]] {
        write_file(directory.path(), changed_path, REFRESHED_CONTENT);
        let after = git_engine::list_diff_files(repo_path, &target).expect("refresh file list");
        assert_eq!(after.len(), CONTROL_NAME_PATHS.len());
        let old = before
            .iter()
            .find(|file| file.new_path.as_deref() == Some(changed_path))
            .expect("previous file");
        let new = after
            .iter()
            .find(|file| file.new_path.as_deref() == Some(changed_path))
            .expect("updated file");
        assert_ne!(old.identity, new.identity);
        let stats =
            git_engine::get_diff_file_stats(repo_path, &target, &[changed_path.to_string()])
                .expect("refreshed stats");
        assert!(
            matches!(stats.as_slice(), [DiffFileStats::Ready { path, additions: 2, deletions: 1, .. }] if path == changed_path)
        );
    }
}

#[test]
fn changed_control_character_names_can_be_selected() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for path in CONTROL_NAME_PATHS {
        write_file(directory.path(), path, INITIAL_CONTENT);
    }
    let mut index = repo.index().expect("index");
    for path in CONTROL_NAME_PATHS {
        index.add_path(std::path::Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    for path in CONTROL_NAME_PATHS {
        write_file(directory.path(), path, CHANGED_CONTENT);
    }
    let repo_path = directory.path().to_str().expect("UTF-8 repository path");
    for path in CONTROL_NAME_PATHS {
        let files = git_engine::get_diff_path_with_checkpoint(
            repo_path,
            &DiffTarget::WorkdirToIndex,
            path,
            &|| Ok(()),
        )
        .expect("select changed path");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].new_path.as_deref(), Some(path));
    }
}
#[test]
fn path_diff_returns_no_files_for_a_clean_tracked_path() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "clean.txt", "clean\n");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("clean.txt")).expect("stage clean file");
    index.write().expect("write index");
    let head = commit_all(&repo, "clean", None);
    assert!(!index.is_empty());
    let path = directory.path().to_str().expect("UTF-8 path");
    let targets = [
        DiffTarget::WorkdirToIndex,
        DiffTarget::IndexToHead,
        DiffTarget::TreeToWorkdir { sha: head.to_string() },
        DiffTarget::TreeToTree { old_sha: head.to_string(), new_sha: head.to_string() },
    ];
    assert_eq!(targets.len(), 4);
    for target in targets {
        let files =
            git_engine::get_diff_path_with_checkpoint(path, &target, "clean.txt", &|| Ok(()))
                .expect("clean path diff");
        assert!(files.is_empty());
        assert!(matches!(
            git_engine::get_diff_file(path, &target, "clean.txt"),
            Err(Error::Diff { .. })
        ));
    }
}

#[test]
fn large_changed_set_lists_metadata_and_loads_one_untracked_body() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    std::fs::create_dir(directory.path().join("vendor")).expect("vendor directory");
    let body = "a".repeat(FILE_BODY_BYTES);
    for index in 0..CHANGED_FILE_COUNT {
        write_file(directory.path(), &format!("vendor/file-{index:04}.txt"), &body);
    }
    assert!(body.len() * CHANGED_FILE_COUNT > RESULT_BUDGET_BYTES);
    let path = directory.path().to_str().expect("UTF-8 path");
    let target = DiffTarget::WorkdirToIndex;
    let files = git_engine::list_diff_files(path, &target).expect("metadata list");
    assert_eq!(files.len(), CHANGED_FILE_COUNT);
    let payload = serde_json::to_vec(&files).expect("serialized metadata");
    assert!(payload.len() < FILE_LIST_BUDGET_BYTES);
    let paths: Vec<String> =
        files.iter().map(|file| file.new_path.clone().expect("untracked path")).collect();
    let mut counted = 0;
    for batch in paths.chunks(32) {
        let counts = git_engine::get_diff_file_stats(path, &target, batch).expect("count batch");
        assert_eq!(counts.len(), batch.len());
        assert!(serde_json::to_vec(&counts).expect("count payload").len() < FILE_LIST_BUDGET_BYTES);
        for count in counts {
            assert!(matches!(
                count,
                DiffFileStats::Ready { additions: 1, deletions: 0, binary: false, .. }
            ));
            counted += 1;
        }
    }
    assert_eq!(counted, CHANGED_FILE_COUNT);
    let first = files.first().expect("nonempty file list");
    assert_eq!(first.status, DiffFileStatus::Added);
    let selected = first.new_path.as_deref().expect("untracked path");
    let detail = git_engine::get_diff_file(path, &target, selected).expect("selected body");
    assert_eq!(detail.new_path.as_deref(), Some(selected));
    assert!(!detail.binary);
    assert_eq!(detail.hunks.len(), 1);
    assert!(detail.hunks[0].selection.is_some());
    assert_eq!(detail.hunks[0].lines[0].raw_content.len(), FILE_BODY_BYTES);
    assert!(serde_json::to_vec(&detail).expect("serialized body").len() < RESULT_BUDGET_BYTES);
    assert!(matches!(git_engine::get_diff_file(path, &target, "vendor"), Err(Error::Diff { .. })));
    assert!(matches!(
        git_engine::get_diff_file(path, &target, "missing.txt"),
        Err(Error::Diff { .. })
    ));
    assert_eq!(repo.index().expect("unchanged index").len(), 0);
}

#[test]
fn lazy_staged_and_historical_files_preserve_binary_deletion_and_context() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "deleted.txt", "original\n");
    write_file(directory.path(), "text.txt", "before\n");
    let mut initial_index = repo.index().expect("initial index");
    initial_index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage initial files");
    initial_index.write().expect("write initial index");
    let initial = commit_all(&repo, "initial", None);
    std::fs::remove_file(directory.path().join("deleted.txt")).expect("remove tracked file");
    write_file(directory.path(), "text.txt", "after\n");
    std::fs::write(directory.path().join("binary.dat"), b"\0binary\xff").expect("binary file");
    let mut index = repo.index().expect("index");
    index.remove_path(std::path::Path::new("deleted.txt")).expect("stage deletion");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage changes");
    index.write().expect("write index");
    let path = directory.path().to_str().expect("UTF-8 path");
    let staged = git_engine::list_diff_files(path, &DiffTarget::IndexToHead).expect("staged list");
    assert_eq!(staged.len(), 3);
    let counts = git_engine::get_diff_file_stats(
        path,
        &DiffTarget::IndexToHead,
        &["binary.dat".into(), "deleted.txt".into(), "text.txt".into(), "missing.txt".into()],
    )
    .expect("mixed count batch");
    assert_eq!(counts.len(), 4);
    assert!(matches!(
        counts[0],
        DiffFileStats::Ready { additions: 0, deletions: 0, binary: true, .. }
    ));
    assert!(matches!(
        counts[1],
        DiffFileStats::Ready { additions: 0, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(
        counts[2],
        DiffFileStats::Ready { additions: 1, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(counts[3], DiffFileStats::Unavailable { .. }));
    let binary = git_engine::get_diff_file(path, &DiffTarget::IndexToHead, "binary.dat")
        .expect("binary body");
    assert!(binary.binary);
    assert!(binary.hunks.is_empty());
    let deleted = git_engine::get_diff_file(path, &DiffTarget::IndexToHead, "deleted.txt")
        .expect("deleted body");
    assert_eq!(deleted.status, DiffFileStatus::Deleted);
    assert!(!deleted.hunks.is_empty());
    let next = commit_all(&repo, "next", Some(initial));
    let historical =
        DiffTarget::TreeToTree { old_sha: initial.to_string(), new_sha: next.to_string() };
    assert_eq!(git_engine::list_diff_files(path, &historical).expect("historical list").len(), 3);
    let text = git_engine::get_diff_file(path, &historical, "text.txt").expect("historical body");
    assert_eq!(text.new_path.as_deref(), Some("text.txt"));
    assert!(text.context.is_some());
    assert!(!text.hunks.is_empty());
    assert!(text.hunks.iter().all(|hunk| hunk.selection.is_none()));
}

#[test]
fn count_batches_reject_duplicate_and_oversized_requests() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let _repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("UTF-8 path");
    let duplicate = vec!["same.txt".into(), "same.txt".into()];
    assert!(matches!(
        git_engine::get_diff_file_stats(path, &DiffTarget::WorkdirToIndex, &duplicate),
        Err(Error::Validation { .. })
    ));
    let oversized: Vec<_> =
        (0..=git_engine::MAX_STATS_PATHS).map(|index| format!("file-{index}.txt")).collect();
    assert!(matches!(
        git_engine::get_diff_file_stats(path, &DiffTarget::WorkdirToIndex, &oversized),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn whole_range_stats_report_truncation_and_honor_cancellation() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
    let empty_tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let old = repo.commit(Some("HEAD"), &signature, &signature, "old", &empty_tree, &[]).unwrap();
    let blob = repo.blob(b"line\n").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    for index in 0..=git_engine::MAX_REVIEW_DIFF_FILES {
        builder.insert(format!("file-{index:04}.txt"), blob, 0o100644).unwrap();
    }
    let new_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let parent = repo.find_commit(old).unwrap();
    let new =
        repo.commit(Some("HEAD"), &signature, &signature, "new", &new_tree, &[&parent]).unwrap();
    let expected =
        repo.diff_tree_to_tree(Some(&empty_tree), Some(&new_tree), None).unwrap().deltas().len();
    assert_eq!(expected, git_engine::MAX_REVIEW_DIFF_FILES + 1);
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let path = directory.path().to_str().unwrap();
    let stats = git_engine::get_diff_file_stats(path, &target, &[]).unwrap();
    assert_eq!(stats.len(), expected);
    assert!(matches!(
        stats.last(),
        Some(DiffFileStats::Truncated { shown, total })
            if *shown as usize == git_engine::MAX_REVIEW_DIFF_FILES && *total as usize == expected
    ));
    assert!(stats[..git_engine::MAX_REVIEW_DIFF_FILES]
        .iter()
        .all(|entry| matches!(entry, DiffFileStats::Ready { .. })));

    let checks = Cell::new(0usize);
    let cancelled =
        git_engine::get_diff_file_stats_with_checkpoint(path, &target, &[], false, &|| {
            checks.set(checks.get() + 1);
            if checks.get() == 3 {
                Err(Error::Validation { reason: "cancelled".into() })
            } else {
                Ok(())
            }
        });
    assert!(matches!(cancelled, Err(Error::Validation { .. })));
    assert_eq!(checks.get(), 3);
}

#[test]
fn whole_range_stats_stop_before_loading_a_blob_over_the_byte_budget() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
    let empty_tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let old = repo.commit(Some("HEAD"), &signature, &signature, "old", &empty_tree, &[]).unwrap();
    let body = vec![b'x'; git_engine::MAX_REVIEW_DIFF_PATCH_BYTES + 1];
    let blob = repo.blob(&body).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("large.txt", blob, 0o100644).unwrap();
    let new_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let parent = repo.find_commit(old).unwrap();
    let new =
        repo.commit(Some("HEAD"), &signature, &signature, "new", &new_tree, &[&parent]).unwrap();
    let expected =
        repo.diff_tree_to_tree(Some(&empty_tree), Some(&new_tree), None).unwrap().deltas().len();
    assert_eq!(expected, 1);
    let target = DiffTarget::TreeToTree { old_sha: old.to_string(), new_sha: new.to_string() };
    let stats =
        git_engine::get_diff_file_stats(directory.path().to_str().unwrap(), &target, &[]).unwrap();
    assert!(matches!(stats.as_slice(), [DiffFileStats::Truncated { shown: 0, total: 1 }]));
}

#[test]
fn summary_identity_refreshes_stats_when_ident_attribute_changes() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), IDENT_FILE, IDENT_ORIGINAL);
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new(IDENT_FILE)).expect("stage file");
    index.write().expect("write index");
    commit_all(&repo, "base", None);
    write_file(directory.path(), IDENT_FILE, IDENT_WORKDIR);

    let repo_path = directory.path().to_str().expect("UTF-8 path");
    let target = DiffTarget::WorkdirToIndex;
    let snapshot = || {
        let files = git_engine::list_diff_files(repo_path, &target).expect("list changed files");
        assert!(!files.is_empty());
        let identity = files
            .iter()
            .find(|file| file.new_path.as_deref() == Some(IDENT_FILE))
            .expect("tracked file")
            .identity
            .clone()
            .expect("file identity");
        let stats = git_engine::get_diff_file_stats(repo_path, &target, &[IDENT_FILE.to_string()])
            .expect("file stats");
        assert_eq!(stats.len(), 1);
        let counts = match stats.as_slice() {
            [DiffFileStats::Ready { path, additions, deletions, binary: false, .. }]
                if path == IDENT_FILE =>
            {
                (*additions, *deletions)
            }
            other => panic!("expected text stats for tracked file, got {other:?}"),
        };
        (identity, counts)
    };

    let plain = snapshot();
    assert_eq!(plain.1, IDENT_UNFILTERED_COUNTS);
    write_file(directory.path(), ".gitattributes", "tracked.txt ident\n");
    let filtered = snapshot();
    assert_eq!(filtered.1, IDENT_FILTERED_COUNTS);
    assert_ne!(plain.0, filtered.0);
    write_file(directory.path(), ".gitattributes", "");
    assert_eq!(snapshot(), plain);
}
