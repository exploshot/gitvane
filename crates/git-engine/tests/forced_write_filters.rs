#![cfg(unix)]

use std::fs;

use git_engine::{GitEnvironmentPolicy, StructuralPolicy, reset_branch, start_merge};
use git2::{FileMode, Repository, Signature};
use shared_types::{ResetMode, ResetRequest};

use crate::common::git_twin::real_git;

fn signature() -> Signature<'static> {
    Signature::now("Forced write filters", "forced@example.test").expect("signature")
}

// F1 (NGG-4248): reset_worktree_to had no filter path at all, so a hard
// reset over a path a smudge/clean filter governs (LFS among them) always
// returned CheckoutFilterUnavailable, where real git's reset --hard works.
// The fix routes a filtered forced write through the same filter session
// an ordinary switch uses.
#[test]
fn hard_reset_writes_a_filtered_path_instead_of_refusing() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let signature = signature();
    let attributes = repository.blob(b"*.bin filter=lfs\n").expect("attributes blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(".gitattributes", attributes, FileMode::Blob.into()).expect("insert attributes");
    let base_blob = repository.blob(b"base content\n").expect("base blob");
    builder.insert("file.bin", base_blob, FileMode::Blob.into()).expect("insert base");
    let base_tree = repository.find_tree(builder.write().expect("write base tree")).expect("tree");
    let base = repository
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit");
    let mut index = repository.index().expect("index");
    index.read_tree(&base_tree).expect("read base tree");
    index.write().expect("write index");
    fs::write(directory.path().join(".gitattributes"), b"*.bin filter=lfs\n")
        .expect("write attributes file");
    fs::write(directory.path().join("file.bin"), b"base content\n").expect("write base file");

    let target_blob = repository.blob(b"target content\n").expect("target blob");
    builder.insert("file.bin", target_blob, FileMode::Blob.into()).expect("insert target");
    let target_tree =
        repository.find_tree(builder.write().expect("write target tree")).expect("tree");
    let parent = repository.find_commit(base).expect("base as commit");
    let target = repository
        .commit(None, &signature, &signature, "target", &target_tree, &[&parent])
        .expect("target commit");

    let mut config = repository.config().expect("config");
    config.set_str("filter.lfs.clean", "cat").expect("set clean");
    config
        .set_str("filter.lfs.smudge", "cat >/dev/null; printf 'smudged content\\n'")
        .expect("set smudge");
    config.set_bool("filter.lfs.required", true).expect("set required");
    drop(config);

    let branch_name = repository.head().expect("HEAD").shorthand().expect("branch name").to_owned();
    let request = ResetRequest {
        branch_name,
        target_oid: target.to_string(),
        target_expression: None,
        mode: ResetMode::Hard,
        expected_oid: None,
        confirm_without_backup: true,
        confirmed_unsaved_paths: Vec::new(),
    };
    reset_branch(
        directory.path().to_str().expect("utf8 path"),
        &request,
        GitEnvironmentPolicy::HonourCaller,
    )
    .expect("a hard reset over a filtered path must write it, not refuse the checkout");

    assert_eq!(
        fs::read(directory.path().join("file.bin")).expect("read file.bin"),
        b"smudged content\n"
    );
}

// Point 5 (NGG-4248): a forced write's filter session fails under the same
// restoring_on_failure rollback an ordinary checkout uses; a missing LFS
// object (the smudge failing) must leave the worktree exactly as it was,
// never half written.
#[test]
fn a_missing_lfs_object_during_a_hard_reset_leaves_the_worktree_unchanged() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let signature = signature();
    let attributes = repository.blob(b"*.bin filter=lfs\n").expect("attributes blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(".gitattributes", attributes, FileMode::Blob.into()).expect("insert attributes");
    let base_blob = repository.blob(b"base content\n").expect("base blob");
    builder.insert("file.bin", base_blob, FileMode::Blob.into()).expect("insert base");
    let base_tree = repository.find_tree(builder.write().expect("write base tree")).expect("tree");
    let base = repository
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit");
    let mut index = repository.index().expect("index");
    index.read_tree(&base_tree).expect("read base tree");
    index.write().expect("write index");
    fs::write(directory.path().join(".gitattributes"), b"*.bin filter=lfs\n")
        .expect("write attributes file");
    fs::write(directory.path().join("file.bin"), b"base content\n").expect("write base file");

    let target_blob = repository.blob(b"target content\n").expect("target blob");
    builder.insert("file.bin", target_blob, FileMode::Blob.into()).expect("insert target");
    let target_tree =
        repository.find_tree(builder.write().expect("write target tree")).expect("tree");
    let parent = repository.find_commit(base).expect("base as commit");
    let target = repository
        .commit(None, &signature, &signature, "target", &target_tree, &[&parent])
        .expect("target commit");

    let mut config = repository.config().expect("config");
    config.set_str("filter.lfs.clean", "cat").expect("set clean");
    config.set_str("filter.lfs.smudge", "false").expect("set smudge");
    config.set_bool("filter.lfs.required", true).expect("set required");
    drop(config);

    let branch_name = repository.head().expect("HEAD").shorthand().expect("branch name").to_owned();
    let request = ResetRequest {
        branch_name,
        target_oid: target.to_string(),
        target_expression: None,
        mode: ResetMode::Hard,
        expected_oid: None,
        confirm_without_backup: true,
        confirmed_unsaved_paths: Vec::new(),
    };
    let outcome = reset_branch(
        directory.path().to_str().expect("utf8 path"),
        &request,
        GitEnvironmentPolicy::HonourCaller,
    );

    assert!(outcome.is_err(), "a missing LFS object must refuse the hard reset");
    assert_eq!(
        fs::read(directory.path().join("file.bin")).expect("read file.bin"),
        b"base content\n",
        "a failed forced write must leave the worktree exactly as it was"
    );
}

// Point 1 (NGG-4248): force_write_paths derived forced from conflicted
// index paths alone, so a filtered write_outside_cone path was silently
// skipped and then lost with the state file create_autostash removed.
#[test]
fn merge_autostash_materializes_a_filtered_edit_outside_the_sparse_cone() {
    test_support::isolate_ambient_git_config();
    let directory = test_support::scratch_repo_path("autostash-filtered-outside-cone");
    fs::create_dir_all(&directory).expect("make repo dir");
    let path = directory.as_path();
    real_git(path, &["init", "-q"]);
    real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    real_git(path, &["config", "user.name", "Forced write filters"]);
    real_git(path, &["config", "user.email", "forced@example.test"]);
    real_git(path, &["config", "commit.gpgsign", "false"]);
    real_git(path, &["config", "filter.lfs.clean", "cat"]);
    real_git(path, &["config", "filter.lfs.smudge", "cat"]);
    real_git(path, &["config", "filter.lfs.required", "true"]);
    fs::write(path.join(".gitattributes"), "excluded/marked.txt filter=lfs\n")
        .expect("write attributes");
    fs::create_dir_all(path.join("included")).expect("make included dir");
    fs::create_dir_all(path.join("excluded")).expect("make excluded dir");
    fs::write(path.join("included/dirty.txt"), "included base\n").expect("write included file");
    fs::write(path.join("excluded/marked.txt"), "excluded base\n").expect("write excluded file");
    real_git(path, &["add", "."]);
    real_git(path, &["commit", "-qm", "base"]);
    real_git(path, &["branch", "topic"]);
    real_git(path, &["checkout", "-q", "topic"]);
    fs::write(path.join("topic-only.txt"), "topic\n").expect("write topic file");
    real_git(path, &["add", "topic-only.txt"]);
    real_git(path, &["commit", "-qm", "topic adds a file"]);
    real_git(path, &["checkout", "-q", "main"]);

    real_git(path, &["sparse-checkout", "init", "--cone"]);
    real_git(path, &["config", "index.sparse", "true"]);
    real_git(path, &["sparse-checkout", "set", "included"]);
    assert!(
        !path.join("excluded/marked.txt").exists(),
        "sparse-checkout must prune the excluded path first"
    );
    fs::create_dir_all(path.join("excluded")).expect("remake excluded dir");
    fs::write(path.join("excluded/marked.txt"), "local edit must survive\n")
        .expect("rematerialize the excluded path");
    real_git(path, &["add", "--sparse", "excluded/marked.txt"]);
    fs::write(path.join("included/dirty.txt"), "forces a real autostash\n")
        .expect("write dirty edit");
    real_git(path, &["config", "merge.autostash", "true"]);

    start_merge(
        path.to_str().expect("utf8 path"),
        "topic",
        false,
        Some("merge topic"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
    .expect("a filtered edit outside the cone must reapply, not vanish with the state file");

    assert_eq!(
        fs::read_to_string(path.join("excluded/marked.txt")).expect("read excluded/marked.txt"),
        "local edit must survive\n",
        "the autostashed edit outside the cone must be written back, not silently skipped"
    );
    assert!(!path.join(".git/MERGE_AUTOSTASH").exists());
}
