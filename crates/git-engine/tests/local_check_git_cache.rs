use std::fs;

use git_engine::stage_local_check_git_revision;
use git2::{Repository, Signature};

const SOURCE_URL: &str = "file:///fixture";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const MAX_OBJECTS: usize = 32;
const MAX_BYTES: u64 = 65_536;

#[test]
fn stages_only_locked_git_revision_without_source_credentials() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let staged = root.path().join("staged");
    fs::create_dir(&cache).expect("cache directory");
    let source_path = cache.join("fixture-abcdef");
    let source = Repository::init_bare(&source_path).expect("source repository");
    source.remote("origin", SOURCE_URL).expect("source remote");
    source
        .config()
        .expect("source config")
        .set_str("credential.helper", "secret-helper")
        .expect("source credential");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let locked_blob = source.blob(b"locked dependency").expect("locked blob");
    let mut locked_tree = source.treebuilder(None).expect("locked treebuilder");
    locked_tree.insert("lib.rs", locked_blob, 0o100644).expect("locked entry");
    let locked_tree = source.find_tree(locked_tree.write().expect("locked tree")).expect("tree");
    let locked = source
        .commit(
            Some("refs/remotes/origin/HEAD"),
            &signature,
            &signature,
            "locked",
            &locked_tree,
            &[],
        )
        .expect("locked commit");
    let unrelated_blob = source.blob(b"unrelated dependency").expect("unrelated blob");
    let mut unrelated_tree = source.treebuilder(None).expect("unrelated treebuilder");
    unrelated_tree.insert("secret.txt", unrelated_blob, 0o100644).expect("unrelated entry");
    let unrelated_tree = source
        .find_tree(unrelated_tree.write().expect("unrelated tree"))
        .expect("unrelated tree object");
    let unrelated = source
        .commit(
            Some("refs/heads/unrelated"),
            &signature,
            &signature,
            "unrelated",
            &unrelated_tree,
            &[],
        )
        .expect("unrelated commit");
    stage_local_check_git_revision(
        &cache,
        &staged,
        SOURCE_URL,
        &locked.to_string(),
        MAX_OBJECTS,
        MAX_BYTES,
    )
    .expect("stage locked revision");
    let target = Repository::open_bare(staged.join("fixture-abcdef")).expect("staged repository");
    assert!(target.find_commit(locked).is_ok());
    assert!(target.find_blob(locked_blob).is_ok());
    assert!(target.find_commit(unrelated).is_err());
    assert!(target.find_blob(unrelated_blob).is_err());
    let config = fs::read_to_string(target.path().join("config")).expect("staged config");
    assert!(!config.contains("credential"));
    assert!(!config.contains("secret-helper"));
    assert_eq!(target.find_remote("origin").expect("staged remote").url().ok(), Some(SOURCE_URL));
}

#[cfg(unix)]
#[test]
fn existing_staged_cache_rejects_symlinked_repository() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let destination = root.path().join("staged");
    fs::create_dir(&cache).expect("cache directory");
    fs::create_dir(&destination).expect("staged directory");
    let source_path = cache.join("fixture-abcdef");
    let source = Repository::init_bare(&source_path).expect("source repository");
    source.remote("origin", SOURCE_URL).expect("source remote");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let tree = source.treebuilder(None).expect("tree builder");
    let tree = source.find_tree(tree.write().expect("tree id")).expect("tree");
    let revision = source
        .commit(Some("refs/remotes/origin/HEAD"), &signature, &signature, "source", &tree, &[])
        .expect("source commit");
    let outside = root.path().join("outside");
    let outside_repository = Repository::init_bare(&outside).expect("outside repository");
    outside_repository.remote("origin", SOURCE_URL).expect("outside remote");
    std::os::unix::fs::symlink(&outside, destination.join("fixture-abcdef"))
        .expect("staged redirect");

    let result = stage_local_check_git_revision(
        &cache,
        &destination,
        SOURCE_URL,
        &revision.to_string(),
        MAX_OBJECTS,
        MAX_BYTES,
    );
    assert!(result.is_err(), "staged cache symlink must be refused");
}

#[cfg(unix)]
#[test]
fn staged_cache_refuses_symlinked_reference_directory() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let destination = root.path().join("staged");
    fs::create_dir(&cache).expect("cache directory");
    let source_path = cache.join("fixture-abcdef");
    let source = Repository::init_bare(&source_path).expect("source repository");
    source.remote("origin", SOURCE_URL).expect("source remote");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let tree = source.treebuilder(None).expect("tree builder");
    let tree = source.find_tree(tree.write().expect("tree id")).expect("tree");
    let revision = source
        .commit(Some("refs/remotes/origin/HEAD"), &signature, &signature, "source", &tree, &[])
        .expect("source commit");
    let target = destination.join("fixture-abcdef");
    Repository::init_bare(&target).expect("staged repository");
    let outside = root.path().join("outside");
    let outside_repository = Repository::init_bare(&outside).expect("outside repository");
    let outside_refs = outside.join("refs/remotes");
    fs::create_dir(&outside_refs).expect("outside references");
    std::os::unix::fs::symlink(&outside_refs, target.join("refs/remotes"))
        .expect("reference redirect");

    let result = stage_local_check_git_revision(
        &cache,
        &destination,
        SOURCE_URL,
        &revision.to_string(),
        MAX_OBJECTS,
        MAX_BYTES,
    );

    assert!(result.is_err(), "redirected reference directory must be refused");
    assert!(outside_repository.find_reference("refs/remotes/origin/HEAD").is_err());
}

#[cfg(unix)]
#[test]
fn staged_cache_refuses_symlinked_object_fanout_before_writing() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let destination = root.path().join("staged");
    fs::create_dir(&cache).expect("cache directory");
    let source_path = cache.join("fixture-abcdef");
    let source = Repository::init_bare(&source_path).expect("source repository");
    source.remote("origin", SOURCE_URL).expect("source remote");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let blob = source.blob(b"fanout target").expect("source blob");
    let mut tree = source.treebuilder(None).expect("tree builder");
    tree.insert("lib.rs", blob, 0o100644).expect("tree entry");
    let tree = source.find_tree(tree.write().expect("tree id")).expect("tree");
    let revision = source
        .commit(Some("refs/remotes/origin/HEAD"), &signature, &signature, "source", &tree, &[])
        .expect("source commit");
    let target = destination.join("fixture-abcdef");
    Repository::init_bare(&target).expect("staged repository");
    let outside = root.path().join("outside");
    fs::create_dir(&outside).expect("outside directory");
    let blob_hex = blob.to_string();
    let (prefix, suffix) = blob_hex.split_at(2);
    std::os::unix::fs::symlink(&outside, target.join("objects").join(prefix))
        .expect("fanout redirect");

    let result = stage_local_check_git_revision(
        &cache,
        &destination,
        SOURCE_URL,
        &revision.to_string(),
        MAX_OBJECTS,
        MAX_BYTES,
    );

    assert!(result.is_err(), "redirected object fanout must be refused");
    assert!(!outside.join(suffix).exists());
    assert_eq!(fs::read_dir(&outside).expect("outside entries").count(), 0);
}
