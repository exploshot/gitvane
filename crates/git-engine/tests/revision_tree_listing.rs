use crate::common;
use test_support::repository as init_repo;
use test_support::stage_all;

use std::collections::BTreeSet;

use common::{commit_all, write_file};
use git_engine::{
    MAX_MANIFEST_TREE_ENTRIES_WALKED, RevisionBlobSource, RevisionTreeListingTruncation,
};
use git2::{IndexEntry, IndexTime, Oid};

const PACKAGE_JSON: &str = "package.json";
const CARGO_TOML: &str = "Cargo.toml";
const README: &str = "README.md";
const NESTED_PACKAGE_JSON: &str = "services/api/package.json";
const REAL_PACKAGE_JSON: &str = "real/package.json";
const SYMLINK_PACKAGE_JSON: &str = "linked/package.json";
const GITLINK_CARGO_TOML: &str = "modules/Cargo.toml";
const MANIFEST_BODY_A: &str = "{\"name\":\"a\"}\n";
const README_BODY: &str = "notes\n";
const SYMLINK_MODE: u32 = 0o120_000;
const GITLINK_MODE: u32 = 0o160_000;
const REGULAR_FILE_MODE: u32 = 0o100_644;
const SYNTHETIC_GITLINK_OID_HEX: &str = "1111111111111111111111111111111111111111";
const MINIMUM_NESTED_MATCH_COUNT: usize = 3;
const NODE_MODULES_DIRECTORY: &str = "node_modules";
const NODE_MODULES_FILLER_PREFIX: &str = "node_modules/filler-";
const NODE_MODULES_PACKAGE_JSON: &str = "node_modules/package.json";
const NODE_MODULES_ENTRY_COUNT: usize = MAX_MANIFEST_TREE_ENTRIES_WALKED + 5;
const _: () = assert!(NODE_MODULES_ENTRY_COUNT > MAX_MANIFEST_TREE_ENTRIES_WALKED);

fn synthetic_index_entry(path: &str, oid: Oid, mode: u32) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: oid,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

fn manifest_name_set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

#[test]
fn manifest_listing_finds_matching_files_at_root_and_nested_depth() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, PACKAGE_JSON, MANIFEST_BODY_A);
    write_file(root, CARGO_TOML, MANIFEST_BODY_A);
    write_file(root, NESTED_PACKAGE_JSON, MANIFEST_BODY_A);
    write_file(root, README, README_BODY);
    stage_all(&repository);
    let oid = commit_all(&repository, "manifests", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");
    let names = manifest_name_set(&[PACKAGE_JSON, CARGO_TOML]);

    let listing = revision.list_blob_paths_by_name(&names).expect("listing succeeds");

    assert!(
        listing.paths.len() >= MINIMUM_NESTED_MATCH_COUNT,
        "expected at least the three fixture manifests, got {:?}",
        listing.paths
    );
    assert!(listing.paths.contains(&PACKAGE_JSON.to_string()));
    assert!(listing.paths.contains(&CARGO_TOML.to_string()));
    assert!(listing.paths.contains(&NESTED_PACKAGE_JSON.to_string()));
    assert!(!listing.paths.iter().any(|path| path == README));
    assert_eq!(listing.truncation, RevisionTreeListingTruncation::Complete);

    for path in &listing.paths {
        let bytes = revision
            .read_blob_bytes(path)
            .expect("a listed path must pass the same repository-relative validation as reads");
        assert!(bytes.is_some(), "listed path {path} unexpectedly missing on read");
    }
}

#[test]
fn manifest_listing_excludes_symlink_and_submodule_entries_named_like_manifests() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, REAL_PACKAGE_JSON, MANIFEST_BODY_A);
    let mut index = stage_all(&repository);
    let symlink_blob = repository.blob(b"../real/package.json").expect("symlink blob");
    index
        .add(&synthetic_index_entry(SYMLINK_PACKAGE_JSON, symlink_blob, SYMLINK_MODE))
        .expect("stage symlink entry");
    let gitlink_oid = Oid::from_str(SYNTHETIC_GITLINK_OID_HEX).expect("synthetic gitlink oid");
    index
        .add(&synthetic_index_entry(GITLINK_CARGO_TOML, gitlink_oid, GITLINK_MODE))
        .expect("stage gitlink entry");
    index.write().expect("write index");
    let oid = commit_all(&repository, "mixed entries", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");
    let names = manifest_name_set(&[PACKAGE_JSON, CARGO_TOML]);

    let listing = revision.list_blob_paths_by_name(&names).expect("listing succeeds");

    assert_eq!(listing.paths, vec![REAL_PACKAGE_JSON.to_string()]);
    assert_eq!(listing.truncation, RevisionTreeListingTruncation::Complete);
}

#[test]
fn manifest_listing_prunes_committed_node_modules_without_failing_the_entries_budget() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, PACKAGE_JSON, MANIFEST_BODY_A);
    let mut index = stage_all(&repository);
    let blob = repository.blob(MANIFEST_BODY_A.as_bytes()).expect("manifest blob");
    for position in 0..NODE_MODULES_ENTRY_COUNT {
        let path = format!("{NODE_MODULES_FILLER_PREFIX}{position:06}");
        index
            .add(&synthetic_index_entry(&path, blob, REGULAR_FILE_MODE))
            .expect("stage synthetic node_modules entry");
    }
    index
        .add(&synthetic_index_entry(NODE_MODULES_PACKAGE_JSON, blob, REGULAR_FILE_MODE))
        .expect("stage node_modules manifest-named entry");
    index.write().expect("write index");
    let oid = commit_all(&repository, "vendored dependency tree", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");
    let names = manifest_name_set(&[PACKAGE_JSON]);

    let listing = revision
        .list_blob_paths_by_name(&names)
        .expect("a committed node_modules must not hard-fail the listing");

    assert_eq!(listing.paths, vec![PACKAGE_JSON.to_string()]);
    assert!(
        !listing.paths.iter().any(|path| path.starts_with(NODE_MODULES_DIRECTORY)),
        "node_modules contents must never be listed, got {:?}",
        listing.paths
    );
    assert_eq!(listing.truncation, RevisionTreeListingTruncation::Complete);
    assert!(
        listing.entries_walked < MAX_MANIFEST_TREE_ENTRIES_WALKED,
        "pruning node_modules must keep the walk under the entries budget, walked {}",
        listing.entries_walked
    );
}

#[test]
fn a_tree_listing_keeps_names_that_are_not_utf8() {
    let directory = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(directory.path()).unwrap();
    let blob = repository.blob(b"content\n").unwrap();
    let mut inner = repository.treebuilder(None).unwrap();
    inner.insert("in.txt", blob, 0o100_644).unwrap();
    let inner = inner.write().unwrap();
    let mut outer = repository.treebuilder(None).unwrap();
    outer.insert(&b"bad\xff.txt"[..], blob, 0o100_644).unwrap();
    outer.insert(&b"dir\xfe"[..], inner, 0o040_000).unwrap();
    let tree = repository.find_tree(outer.write().unwrap()).unwrap();
    let author = git2::Signature::now("Author", "author@example.invalid").unwrap();
    repository.commit(Some("HEAD"), &author, &author, "names", &tree, &[]).unwrap();

    let listed =
        git_engine::list_tree(directory.path().to_str().unwrap(), "HEAD", None, true).unwrap();

    let shown: Vec<String> =
        listed.iter().map(|entry| git_engine::shown_path(&entry.path)).collect();
    assert_eq!(shown, [r"bad\xff.txt (name not UTF-8)", r"dir\xfe/in.txt (name not UTF-8)"]);
}
