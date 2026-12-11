use crate::common;

use std::collections::BTreeSet;

use common::{commit_all, test_signature, write_file};
use git_engine::{
    MAX_MANIFEST_BLOB_BYTES, MAX_MANIFEST_MATCHES, MAX_MANIFEST_TREE_DEPTH,
    MAX_MANIFEST_TREE_ENTRIES_WALKED, RevisionBlobSource, RevisionTreeListingTruncation,
};
use git2::{Index, IndexEntry, IndexTime, Oid, Repository};
use shared_errors::Error;

const PACKAGE_JSON: &str = "package.json";
const CARGO_TOML: &str = "Cargo.toml";
const CARGO_LOCK: &str = "Cargo.lock";
const README: &str = "README.md";
const NESTED_PACKAGE_JSON: &str = "services/api/package.json";
const REAL_PACKAGE_JSON: &str = "real/package.json";
const SYMLINK_PACKAGE_JSON: &str = "linked/package.json";
const GITLINK_CARGO_TOML: &str = "modules/Cargo.toml";
const MANIFEST_BODY_A: &str = "{\"name\":\"a\"}\n";
const MANIFEST_BODY_B: &str = "{\"name\":\"b\"}\n";
const README_BODY: &str = "notes\n";
const NOTES_TODO: &str = "notes/todo.txt";
const TODO_FILE_NAME: &str = "todo.txt";
const SYMLINK_MODE: u32 = 0o120_000;
const GITLINK_MODE: u32 = 0o160_000;
const REGULAR_FILE_MODE: u32 = 0o100_644;
const SYNTHETIC_GITLINK_OID_HEX: &str = "1111111111111111111111111111111111111111";
const OVERFLOW_PATH_PREFIX: &str = "generated/pkg-";
const OVERFLOW_MATCH_COUNT: usize = MAX_MANIFEST_MATCHES + 1;
const MINIMUM_NESTED_MATCH_COUNT: usize = 3;
const NODE_MODULES_DIRECTORY: &str = "node_modules";
const NODE_MODULES_FILLER_PREFIX: &str = "node_modules/filler-";
const NODE_MODULES_PACKAGE_JSON: &str = "node_modules/package.json";
const NODE_MODULES_ENTRY_COUNT: usize = MAX_MANIFEST_TREE_ENTRIES_WALKED + 5;
const DEEP_DIRECTORY_LEVELS: usize = MAX_MANIFEST_TREE_DEPTH + 8;
const DEEP_DIRECTORY_PREFIX: &str = "d";
const FLAT_TREE_ENTRY_PREFIX: &str = "generated-file-";
const FLAT_TREE_ENTRY_COUNT: usize = MAX_MANIFEST_TREE_ENTRIES_WALKED + 1;

const _: () = assert!(OVERFLOW_MATCH_COUNT > MAX_MANIFEST_MATCHES);
const _: () = assert!(NODE_MODULES_ENTRY_COUNT > MAX_MANIFEST_TREE_ENTRIES_WALKED);
const _: () = assert!(DEEP_DIRECTORY_LEVELS > MAX_MANIFEST_TREE_DEPTH);
const _: () = assert!(FLAT_TREE_ENTRY_COUNT > MAX_MANIFEST_TREE_ENTRIES_WALKED);

fn init_repo() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = Repository::init(directory.path()).expect("repository");
    (directory, repository)
}

fn stage_all(repository: &Repository) -> Index {
    let mut index = repository.index().expect("index");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage fixture files");
    index.write().expect("write index");
    index
}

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

fn deep_manifest_path(levels: usize, leaf: &str) -> String {
    let mut segments: Vec<String> =
        (0..levels).map(|level| format!("{DEEP_DIRECTORY_PREFIX}{level:03}")).collect();
    segments.push(leaf.to_string());
    segments.join("/")
}

fn build_flat_tree(repository: &Repository, entry_count: usize, blob_oid: Oid) -> Oid {
    let mut builder = repository.treebuilder(None).expect("tree builder");
    for index in 0..entry_count {
        let name = format!("{FLAT_TREE_ENTRY_PREFIX}{index:06}");
        let mode = i32::try_from(REGULAR_FILE_MODE).expect("regular file mode fits i32");
        builder.insert(&name, blob_oid, mode).expect("insert synthetic flat tree entry");
    }
    builder.write().expect("write synthetic flat tree")
}

fn commit_tree_directly(repository: &Repository, tree_oid: Oid, message: &str) -> Oid {
    let tree = repository.find_tree(tree_oid).expect("find synthetic tree");
    let signature = test_signature();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &[])
        .expect("commit synthetic tree")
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
fn manifest_listing_excludes_non_matching_file_names() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, README, README_BODY);
    write_file(root, NOTES_TODO, README_BODY);
    stage_all(&repository);
    let oid = commit_all(&repository, "no manifests", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");

    let fixture_names = manifest_name_set(&[README, TODO_FILE_NAME]);
    let fixture_listing =
        revision.list_blob_paths_by_name(&fixture_names).expect("listing succeeds");
    assert_eq!(
        fixture_listing.paths,
        vec![README.to_string(), NOTES_TODO.to_string()],
        "fixture must contain both non-manifest blobs before the manifest set is asserted empty"
    );

    let manifest_names = manifest_name_set(&[PACKAGE_JSON, CARGO_TOML]);
    let listing = revision.list_blob_paths_by_name(&manifest_names).expect("listing succeeds");

    assert!(listing.paths.is_empty(), "expected no manifest matches, got {:?}", listing.paths);
    assert_eq!(listing.truncation, RevisionTreeListingTruncation::Complete);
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
fn manifest_listing_rejects_more_matches_than_the_configured_cap() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, README, README_BODY);
    let mut index = stage_all(&repository);
    let blob = repository.blob(MANIFEST_BODY_A.as_bytes()).expect("manifest blob");
    for position in 0..OVERFLOW_MATCH_COUNT {
        let path = format!("{OVERFLOW_PATH_PREFIX}{position:03}/{PACKAGE_JSON}");
        index
            .add(&synthetic_index_entry(&path, blob, REGULAR_FILE_MODE))
            .expect("stage synthetic manifest entry");
    }
    index.write().expect("write index");
    let oid = commit_all(&repository, "overflow", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");
    let names = manifest_name_set(&[PACKAGE_JSON]);

    let listing = revision.list_blob_paths_by_name(&names).expect("listing");

    assert_eq!(listing.truncation, RevisionTreeListingTruncation::MatchesBudgetExceeded);
    assert_eq!(listing.paths.len(), MAX_MANIFEST_MATCHES);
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
fn manifest_listing_prunes_a_subtree_deeper_than_the_depth_budget_and_reports_it() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, PACKAGE_JSON, MANIFEST_BODY_A);
    let mut index = stage_all(&repository);
    let blob = repository.blob(MANIFEST_BODY_A.as_bytes()).expect("manifest blob");
    let deep_path = deep_manifest_path(DEEP_DIRECTORY_LEVELS, PACKAGE_JSON);
    index
        .add(&synthetic_index_entry(&deep_path, blob, REGULAR_FILE_MODE))
        .expect("stage synthetic deep manifest entry");
    index.write().expect("write index");
    let oid = commit_all(&repository, "deeply nested manifest", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");
    let names = manifest_name_set(&[PACKAGE_JSON]);

    let listing = revision
        .list_blob_paths_by_name(&names)
        .expect("depth overflow must prune the subtree, not fail the listing");

    assert_eq!(listing.paths, vec![PACKAGE_JSON.to_string()]);
    assert!(
        !listing.paths.contains(&deep_path),
        "the deeply nested manifest must have been pruned, got {:?}",
        listing.paths
    );
    assert_eq!(listing.truncation, RevisionTreeListingTruncation::DepthBudgetPruned);
}

#[test]
fn manifest_listing_reports_the_entries_budget_on_a_non_vendored_tree() {
    let (directory, repository) = init_repo();
    let blob_oid = repository.blob(MANIFEST_BODY_A.as_bytes()).expect("manifest blob");
    let tree_oid = build_flat_tree(&repository, FLAT_TREE_ENTRY_COUNT, blob_oid);
    let oid = commit_tree_directly(&repository, tree_oid, "flat oversized non-vendored tree");

    let root = directory.path();
    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");
    let names = manifest_name_set(&[PACKAGE_JSON]);

    let listing = revision
        .list_blob_paths_by_name(&names)
        .expect("an over-budget non-vendored tree must not hard-fail the listing");

    assert_eq!(listing.truncation, RevisionTreeListingTruncation::EntriesWalkedBudgetExceeded);
    assert_eq!(listing.entries_walked, MAX_MANIFEST_TREE_ENTRIES_WALKED + 1);
}

#[test]
fn reading_manifest_blob_bytes_over_the_cap_is_refused() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    let oversized_body = "a".repeat(MAX_MANIFEST_BLOB_BYTES + 1);
    write_file(root, CARGO_LOCK, &oversized_body);
    stage_all(&repository);
    let oid = commit_all(&repository, "oversized manifest", None);

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let revision = source.revision(&oid.to_string()).expect("resolve revision");

    let result = revision.read_blob_bytes(CARGO_LOCK);

    assert!(matches!(result, Err(Error::Validation { .. })), "expected a typed size-cap error");
}

#[test]
fn reading_manifest_blob_bytes_at_an_older_revision_returns_the_older_bytes() {
    let (directory, repository) = init_repo();
    let root = directory.path();
    write_file(root, PACKAGE_JSON, MANIFEST_BODY_A);
    stage_all(&repository);
    let first_oid = commit_all(&repository, "first", None);

    write_file(root, PACKAGE_JSON, MANIFEST_BODY_B);
    stage_all(&repository);
    let second_oid = commit_all(&repository, "second", Some(first_oid));

    let source = RevisionBlobSource::open(root.to_str().expect("utf8 path")).expect("open source");
    let older = source.revision(&first_oid.to_string()).expect("resolve older revision");
    let newer = source.revision(&second_oid.to_string()).expect("resolve newer revision");

    let older_bytes = older.read_blob_bytes(PACKAGE_JSON).expect("older read succeeds");
    let newer_bytes = newer.read_blob_bytes(PACKAGE_JSON).expect("newer read succeeds");

    assert_eq!(older_bytes, Some(MANIFEST_BODY_A.as_bytes().to_vec()));
    assert_eq!(newer_bytes, Some(MANIFEST_BODY_B.as_bytes().to_vec()));
    assert_ne!(older_bytes, newer_bytes);
}

#[test]
fn bare_repository_reads_manifest_bytes_at_an_exact_revision_without_a_workdir() {
    let directory = tempfile::tempdir().expect("temporary bare repository");
    let repository = Repository::init_bare(directory.path()).expect("bare repository");
    let blob = repository.blob(MANIFEST_BODY_A.as_bytes()).expect("manifest blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(PACKAGE_JSON, blob, REGULAR_FILE_MODE as i32).expect("manifest entry");
    let oid = commit_tree_directly(&repository, builder.write().expect("tree written"), "fixture");
    assert!(repository.workdir().is_none());
    let source = RevisionBlobSource::open(directory.path().to_str().expect("UTF-8 path"))
        .expect("bare revision source");
    let reader = source.revision(&oid.to_string()).expect("exact revision");
    let listing = reader
        .list_blob_paths_by_name(&manifest_name_set(&[PACKAGE_JSON]))
        .expect("manifest listing");
    assert!(!listing.paths.is_empty());
    assert!(listing.entries_walked >= listing.paths.len());
    assert_eq!(listing.paths, [PACKAGE_JSON]);
    assert_eq!(
        reader.read_blob_bytes(PACKAGE_JSON).expect("blob read"),
        Some(MANIFEST_BODY_A.as_bytes().to_vec())
    );
}

#[test]
fn revision_source_rejects_git_directory_of_a_repository_with_a_workdir() {
    let (_directory, repository) = init_repo();
    assert!(matches!(
        RevisionBlobSource::open(repository.path().to_str().expect("UTF-8 Git directory")),
        Err(Error::Validation { .. })
    ));
}
