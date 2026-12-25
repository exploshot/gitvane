use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git_engine::{
    GitEnvironmentPolicy, SystemIndexLockWait, checkout_branch, get_repository_status,
};
use shared_types::CheckoutRequest;

use super::status_matches_git::{git, write};

const HOSTILE_DEPTH: usize = 2_100;
const INDEX_CHECKSUM: [u8; 20] = [0; 20];
const SHARED_ID: [u8; 20] = [7; 20];
const DOUBLINGS: usize = 40;
const LONG_NAME: usize = 200;
const NOTICE_LOCK: &str = "if test -e .git/index.lock; then echo held; else echo free; fi \
                           >> .git/lock-seen; cat";

fn checkout(root: &Path, target: &str) -> Result<(), shared_errors::Error> {
    checkout_branch(
        root.to_str().unwrap(),
        &CheckoutRequest { target: target.to_owned() },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .map(|_| ())
}

fn with_branches(root: &Path, attributes: &str) {
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Safety fixture"]);
    git(root, &["config", "user.email", "safety@example.test"]);
    git(root, &["config", "filter.plain.clean", "cat"]);
    git(root, &["config", "filter.plain.smudge", "cat"]);
    write(root, ".gitattributes", attributes);
    write(root, "file.txt", "base\n");
    write(root, "folder/file.txt", "base\n");
    write(root, "steady.txt", "steady\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["checkout", "-q", "-b", "changed"]);
    write(root, "file.txt", "changed on the other branch\n");
    write(root, "folder/file.txt", "changed on the other branch\n");
    git(root, &["commit", "-q", "-a", "-m", "changed"]);
    git(root, &["checkout", "-q", "-b", "deleted", "main"]);
    git(root, &["rm", "-q", "file.txt", "folder/file.txt"]);
    git(root, &["commit", "-q", "-m", "deleted"]);
    git(root, &["checkout", "-q", "main"]);
}

fn for_each_switch(run: impl Fn(&Path, &str, &str)) {
    for attributes in ["", "*.txt filter=plain\n"] {
        for target in ["changed", "deleted"] {
            let directory = tempfile::tempdir().unwrap();
            with_branches(directory.path(), attributes);
            run(directory.path(), target, &format!("{target} with '{attributes}'"));
        }
    }
}

#[test]
fn a_switch_keeps_the_edits_that_an_index_flag_hides() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        for_each_switch(|root, target, case| {
            git(root, &["update-index", flag, "file.txt"]);
            write(root, "file.txt", "my own work\n");
            assert!(checkout(root, target).is_err(), "{flag} {case}");
            let kept = fs::read_to_string(root.join("file.txt")).unwrap();
            assert_eq!(kept, "my own work\n", "{flag} {case}");
        });
    }
}

#[test]
fn a_switch_keeps_an_untracked_file_that_stands_where_a_folder_was() {
    for_each_switch(|root, target, case| {
        fs::remove_dir_all(root.join("folder")).unwrap();
        write(root, "folder", "my own work\n");
        assert!(checkout(root, target).is_err(), "{case}");
        let kept = fs::read_to_string(root.join("folder")).unwrap();
        assert_eq!(kept, "my own work\n", "{case}");
    });
}

#[test]
fn the_index_is_locked_while_filters_run() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "*.txt filter=plain\n");
    git(root, &["config", "filter.plain.smudge", NOTICE_LOCK]);
    checkout(root, "changed").unwrap();
    let seen = root.join(".git/lock-seen");
    let during_checkout = fs::read_to_string(&seen).unwrap();
    assert_eq!(during_checkout, "held\nheld\n");
    fs::remove_file(&seen).unwrap();

    git(root, &["config", "filter.plain.clean", NOTICE_LOCK]);
    write(root, "file.txt", "staged by the app\n");
    git_engine::stage_pathspec_with_retry(
        root.to_str().unwrap(),
        &["file.txt".to_owned()],
        false,
        &mut SystemIndexLockWait,
        || Ok(()),
    )
    .unwrap();
    let during_staging = fs::read_to_string(&seen).unwrap();
    assert!(during_staging.starts_with("held\n"), "{during_staging}");
    assert!(!root.join(".git/index.lock").exists());
}

#[test]
fn a_folder_without_access_stops_neither_status_nor_staging() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    write(root, "data/private.db", "of another user\n");
    write(root, "new.txt", "new\n");
    fs::set_permissions(root.join("data"), fs::Permissions::from_mode(0o000)).unwrap();
    let status = get_repository_status(root.to_str().unwrap());
    let staged = git_engine::stage_pathspec_with_retry(
        root.to_str().unwrap(),
        &["new.txt".to_owned(), "steady.txt".to_owned(), ".".to_owned()],
        false,
        &mut SystemIndexLockWait,
        || Ok(()),
    );
    fs::set_permissions(root.join("data"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(status.unwrap().entries.iter().any(|entry| entry.path == "new.txt"));
    assert!(staged.unwrap().paths.iter().any(|path| path == "new.txt"));
}

#[test]
fn an_index_out_of_order_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    let file = root.join(".git/index");
    let mut index = fs::read(&file).unwrap();
    let name = b"file.txt\0";
    let at = index.windows(name.len()).position(|bytes| bytes == name).unwrap();
    index[at] = b'z';
    fs::write(&file, index).unwrap();
    assert!(get_repository_status(root.to_str().unwrap()).is_err());
}

fn nested_tree(repo: &git2::Repository) -> git2::Oid {
    let blob = repo.blob(b"deep\n").unwrap();
    let mut item = (blob, i32::from(git2::FileMode::Blob));
    for _ in 0..HOSTILE_DEPTH {
        let mut builder = repo.treebuilder(None).unwrap();
        builder.insert("d", item.0, item.1).unwrap();
        item = (builder.write().unwrap(), i32::from(git2::FileMode::Tree));
    }
    item.0
}

#[test]
fn folders_nested_without_end_are_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    let nested = [b"\0-1 1\n".to_vec(), b"d\0-1 1\n".repeat(HOSTILE_DEPTH)].concat();
    let index = [
        b"DIRC\0\0\0\x02\0\0\0\0TREE".as_slice(),
        &u32::try_from(nested.len()).unwrap().to_be_bytes(),
        &nested,
        &INDEX_CHECKSUM,
    ]
    .concat();
    let stock = fs::read(root.join(".git/index")).unwrap();
    fs::write(root.join(".git/index"), index).unwrap();
    assert!(get_repository_status(root.to_str().unwrap()).is_err());
    fs::write(root.join(".git/index"), stock).unwrap();
    assert!(get_repository_status(root.to_str().unwrap()).is_ok());

    let repo = git2::Repository::open(root).unwrap();
    let author = test_support::test_signature();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let tree = repo.find_tree(nested_tree(&repo)).unwrap();
    repo.commit(Some("HEAD"), &author, &author, "deep", &tree, &[&parent]).unwrap();
    assert!(get_repository_status(root.to_str().unwrap()).is_err());
}

#[test]
fn attributes_outside_the_sparse_patterns_apply_to_the_files_that_are_written() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    git(root, &["checkout", "-q", "-b", "with-rule"]);
    write(root, ".gitattributes", "*.txt eol=crlf\n");
    write(root, "file.txt", "with a rule\n");
    git(root, &["commit", "-q", "-a", "-m", "with a rule"]);
    git(root, &["checkout", "-q", "-b", "without-rule"]);
    git(root, &["rm", "-q", ".gitattributes"]);
    write(root, "file.txt", "without a rule\n");
    git(root, &["commit", "-q", "-a", "-m", "without a rule"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["config", "core.sparseCheckout", "true"]);
    write(root, ".git/info/sparse-checkout", "/*\n!/.gitattributes\n");
    for (target, content) in
        [("with-rule", "with a rule\r\n"), ("without-rule", "without a rule\n")]
    {
        checkout(root, target).unwrap();
        assert_eq!(fs::read_to_string(root.join("file.txt")).unwrap(), content, "{target}");
    }
}

#[test]
fn a_changed_file_outside_the_sparse_patterns_refuses_the_switch() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Safety fixture"]);
    git(root, &["config", "user.email", "safety@example.test"]);
    write(root, "outside.txt", "base\n");
    write(root, "tracked.txt", "base\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["checkout", "-q", "-b", "topic"]);
    write(root, "outside.txt", "topic outside\n");
    write(root, "tracked.txt", "topic tracked\n");
    git(root, &["commit", "-q", "-a", "-m", "topic"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["config", "core.sparseCheckout", "true"]);
    write(root, ".git/info/sparse-checkout", "/*\n!/outside.txt\n");
    git(root, &["sparse-checkout", "reapply"]);
    write(root, "outside.txt", "the user's own unsaved edit\n");
    let repo = git2::Repository::open(root).unwrap();
    let entry = repo.index().unwrap().get_path(Path::new("outside.txt"), 0).unwrap();
    assert_ne!(entry.flags_extended & 0x4000, 0, "the fixture entry must carry skip-worktree");
    let before_head = repo.head().unwrap().target();
    let before_index = fs::read(root.join(".git/index")).unwrap();
    assert!(checkout(root, "topic").is_err());
    assert_eq!(
        git2::Repository::open(root).unwrap().head().unwrap().target(),
        before_head,
        "a refused switch must not move HEAD"
    );
    assert_eq!(
        fs::read(root.join(".git/index")).unwrap(),
        before_index,
        "a refused switch must not change the index"
    );
    assert_eq!(
        fs::read_to_string(root.join("outside.txt")).unwrap(),
        "the user's own unsaved edit\n",
        "a refused switch must not touch the dirty file outside the sparse patterns"
    );
    assert_eq!(fs::read_to_string(root.join("tracked.txt")).unwrap(), "base\n");
}

#[test]
fn an_absent_file_outside_the_sparse_patterns_switches_cleanly() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Safety fixture"]);
    git(root, &["config", "user.email", "safety@example.test"]);
    write(root, "outside.txt", "base\n");
    write(root, "tracked.txt", "base\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["checkout", "-q", "-b", "topic"]);
    write(root, "outside.txt", "topic outside\n");
    write(root, "tracked.txt", "topic tracked\n");
    git(root, &["commit", "-q", "-a", "-m", "topic"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["config", "core.sparseCheckout", "true"]);
    write(root, ".git/info/sparse-checkout", "/*\n!/outside.txt\n");
    fs::remove_file(root.join("outside.txt")).unwrap();
    checkout(root, "topic").unwrap();
    assert!(!root.join("outside.txt").exists());
    assert_eq!(fs::read_to_string(root.join("tracked.txt")).unwrap(), "topic tracked\n");
    let repo = git2::Repository::open(root).unwrap();
    let index = repo.index().unwrap();
    let entry = index.get_path(Path::new("outside.txt"), 0).unwrap();
    let topic_oid = repo
        .find_branch("topic", git2::BranchType::Local)
        .unwrap()
        .get()
        .peel_to_tree()
        .unwrap()
        .get_path(Path::new("outside.txt"))
        .unwrap()
        .id();
    assert_eq!(entry.id, topic_oid, "the index entry must hold the target's blob");
    assert_ne!(
        entry.flags_extended & 0x4000,
        0,
        "the entry must carry skip-worktree for an excluded, never-dirty path"
    );
    let status = get_repository_status(root.to_str().unwrap()).unwrap();
    let outside = status.entries.iter().find(|entry| entry.path == "outside.txt");
    assert!(outside.is_none(), "an excluded, clean path must not show as changed");
}

fn index_with(entries: &[u8], count: u8, extension: &[u8]) -> Vec<u8> {
    [b"DIRC\0\0\0\x02\0\0\0".as_slice(), &[count], entries, extension, &INDEX_CHECKSUM].concat()
}

fn is_refused(root: &Path, index: &[u8]) {
    fs::write(root.join(".git/index"), index).unwrap();
    assert!(get_repository_status(root.to_str().unwrap()).is_err());
    assert!(git2::Repository::open(root).unwrap().index().is_err());
}

#[test]
fn a_shared_index_that_names_itself_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    let index = index_with(b"", 0, &[b"link\0\0\0\x14".as_slice(), &SHARED_ID].concat());
    let shared = git2::Oid::from_bytes(&SHARED_ID).unwrap();
    fs::write(root.join(format!(".git/sharedindex.{shared}")), &index).unwrap();
    is_refused(root, &index);
}

fn sparse_index(tree: git2::Oid) -> Vec<u8> {
    let entry = [
        [0; 24].as_slice(),
        &u32::from(git2::FileMode::Tree).to_be_bytes(),
        &[0; 12],
        tree.as_bytes(),
        b"\0\x02d/",
        &[0; 8],
    ]
    .concat();
    index_with(&entry, 1, b"sdir\0\0\0\0")
}

#[test]
fn a_sparse_directory_without_end_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    let repo = git2::Repository::open(root).unwrap();
    let mode = i32::from(git2::FileMode::Tree);
    let deep = nested_tree(&repo);
    let mut wide = repo.head().unwrap().peel_to_tree().unwrap().id();
    fs::write(root.join(".git/index"), sparse_index(wide)).unwrap();
    assert_eq!(repo.index().unwrap().len(), 4);
    for _ in 0..DOUBLINGS {
        let mut builder = repo.treebuilder(None).unwrap();
        for letter in ["a", "b"] {
            builder.insert(letter.repeat(LONG_NAME), wide, mode).unwrap();
        }
        wide = builder.write().unwrap();
    }
    for tree in [deep, wide] {
        is_refused(root, &sparse_index(tree));
    }
}

#[test]
fn an_empty_path_or_a_folder_in_an_ordinary_index_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    with_branches(root, "");
    let repo = git2::Repository::open(root).unwrap();
    let mut folder = sparse_index(repo.head().unwrap().peel_to_tree().unwrap().id());
    let signature = folder.windows(4).position(|bytes| bytes == b"sdir").unwrap();
    folder.drain(signature..signature + 8);
    is_refused(root, &folder);
}
