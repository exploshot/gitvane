use std::fs;

use git_engine::history_purge::{finalize_history_purge, purge_history};
use shared_errors::Error;
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use test_support::git;

const ENV: git_engine::GitEnvironmentPolicy = git_engine::GitEnvironmentPolicy::ScrubInherited;

fn init_repo(path: &std::path::Path) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
}

fn scrub_request() -> PurgeRequest {
    PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"scratch.txt".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    }
}

fn add_scratch_commit(path: &std::path::Path) {
    fs::write(path.join("scratch.txt"), b"scrub me").unwrap();
    git(path, &["add", "scratch.txt"]);
    git(path, &["commit", "-qm", "scratch"]);
}

fn run_purge_and_finalize(path: &std::path::Path) {
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
}

fn object_exists(path: &std::path::Path, oid: &str) -> bool {
    test_support::git_command(path).args(["cat-file", "-e", oid]).output().unwrap().status.success()
}

fn local_hostname() -> String {
    let output = std::process::Command::new("hostname").output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn fsck_is_clean_after_a_finalized_purge() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    fs::write(path.join("readme"), b"first").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "root"]);
    add_scratch_commit(path);
    run_purge_and_finalize(path);
    let output =
        test_support::git_command(path).args(["fsck", "--full", "--no-dangling"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn graft_protects_the_fake_parent_and_the_real_parent_through_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    fs::write(path.join("readme"), b"orphan").unwrap();
    git(path, &["add", "readme"]);
    let orphan = git(path, &["commit-tree", &git(path, &["write-tree"]), "-m", "orphan"]);
    git(path, &["checkout", "-qb", "main"]);
    fs::write(path.join("readme"), b"root").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "root"]);
    let real_root = git(path, &["rev-parse", "HEAD"]);
    fs::write(path.join("readme"), b"child").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "child"]);
    let child = git(path, &["rev-parse", "HEAD"]);
    fs::write(path.join(".git/info/grafts"), format!("{child} {orphan}\n")).unwrap();
    assert_eq!(git(path, &["rev-parse", "HEAD^"]), orphan);
    add_scratch_commit(path);
    run_purge_and_finalize(path);
    assert!(object_exists(path, &orphan), "grafted fake parent must survive");
    assert!(object_exists(path, &real_root), "the real recorded parent must survive");
    let output =
        test_support::git_command(path).args(["fsck", "--full", "--no-dangling"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn replace_ref_protects_both_the_replaced_and_the_replacement_object() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    fs::write(path.join("readme"), b"replaced").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "replaced"]);
    let replaced = git(path, &["rev-parse", "HEAD"]);
    fs::write(path.join("readme"), b"replacement").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "replacement", "--amend"]);
    let replacement = git(path, &["rev-parse", "HEAD"]);
    assert_ne!(replaced, replacement);
    git(path, &["update-ref", &format!("refs/replace/{replaced}"), &replacement]);
    add_scratch_commit(path);
    run_purge_and_finalize(path);
    assert!(object_exists(path, &replaced), "the replaced object must survive");
    assert!(object_exists(path, &replacement), "the replacement object must survive");
}

#[test]
fn precious_objects_extension_refuses_the_finalize_gc_step() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    add_scratch_commit(path);
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
    git(path, &["config", "core.repositoryformatversion", "1"]);
    git(path, &["config", "extensions.preciousObjects", "true"]);
    let error = finalize_history_purge(path, &report.purge_id, ENV).unwrap_err();
    assert!(matches!(error, Error::HistoryPurgeRefused { .. }), "{error}");
}

#[test]
fn reuc_index_extension_protects_the_unmerged_stage_blobs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    fs::write(path.join("c.txt"), b"base\n").unwrap();
    git(path, &["add", "c.txt"]);
    git(path, &["commit", "-qm", "base"]);
    let default_branch = git(path, &["symbolic-ref", "--short", "HEAD"]);
    git(path, &["checkout", "-qb", "branch-a"]);
    fs::write(path.join("c.txt"), b"a-side\n").unwrap();
    git(path, &["commit", "-qam", "a-side"]);
    git(path, &["checkout", "-qb", "branch-b", &default_branch]);
    fs::write(path.join("c.txt"), b"b-side\n").unwrap();
    git(path, &["commit", "-qam", "b-side"]);
    git(path, &["checkout", "-q", "branch-a"]);
    test_support::git_command(path).args(["merge", "branch-b"]).output().unwrap();
    fs::write(path.join("c.txt"), b"resolved\n").unwrap();
    git(path, &["add", "c.txt"]);
    git(path, &["commit", "-qm", "resolved merge"]);
    let reuc =
        test_support::git_command(path).args(["ls-files", "--resolve-undo"]).output().unwrap();
    assert!(reuc.status.success(), "{}", String::from_utf8_lossy(&reuc.stderr));
    let reuc_text = String::from_utf8(reuc.stdout).unwrap();
    let stage_oids: Vec<String> =
        reuc_text.lines().map(|line| line.split_whitespace().nth(1).unwrap().to_owned()).collect();
    assert_eq!(stage_oids.len(), 3, "{reuc_text}");
    git(path, &["branch", "-D", "branch-b"]);
    add_scratch_commit(path);
    run_purge_and_finalize(path);
    for oid in &stage_oids {
        assert!(object_exists(path, oid), "REUC stage blob {oid} must survive the purge");
    }
    let output =
        test_support::git_command(path).args(["fsck", "--full", "--no-dangling"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_killed_process_leaves_a_stale_gc_lock_that_purge_recovers() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    add_scratch_commit(path);
    let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
    let dead_pid = child.id();
    child.kill().unwrap();
    child.wait().unwrap();
    fs::write(path.join(".git/gc.pid"), format!("{dead_pid} {}", local_hostname())).unwrap();
    run_purge_and_finalize(path);
    let output =
        test_support::git_command(path).args(["fsck", "--full", "--no-dangling"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_live_process_gc_lock_in_gits_own_format_refuses_purge() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    add_scratch_commit(path);
    fs::write(path.join(".git/gc.pid"), format!("{} {}", std::process::id(), local_hostname()))
        .unwrap();
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
    let error = finalize_history_purge(path, &report.purge_id, ENV).unwrap_err();
    assert!(matches!(error, Error::HistoryPurgeRefused { .. }), "{error}");
}

#[test]
fn a_stale_gc_lock_older_than_twelve_hours_is_recovered_even_with_a_live_pid() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    add_scratch_commit(path);
    let lock_path = path.join(".git/gc.pid");
    fs::write(&lock_path, format!("{} {}", std::process::id(), local_hostname())).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(13 * 60 * 60);
    let epoch = old.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let touch = std::process::Command::new("touch")
        .args(["-d", &format!("@{epoch}"), lock_path.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(touch.success());
    run_purge_and_finalize(path);
    let output =
        test_support::git_command(path).args(["fsck", "--full", "--no-dangling"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn detached_commit_in_the_main_checkouts_head_reflog_survives_purge_from_a_linked_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    fs::write(path.join("readme"), b"base").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "base"]);
    let default_branch = git(path, &["symbolic-ref", "--short", "HEAD"]);
    git(path, &["checkout", "-q", "--detach"]);
    fs::write(path.join("readme"), b"detached").unwrap();
    git(path, &["commit", "-qam", "detached work"]);
    let detached = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "-q", &default_branch]);
    let worktree_path = path.join("linked");
    git(path, &["worktree", "add", "-q", worktree_path.to_str().unwrap(), "-b", "linked-branch"]);
    add_scratch_commit(&worktree_path);
    run_purge_and_finalize(&worktree_path);
    assert!(
        object_exists(path, &detached),
        "the main checkout's HEAD reflog must still protect the detached commit"
    );
}

#[test]
fn a_cache_tree_entry_with_no_ref_protects_its_tree_through_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    fs::write(path.join("readme"), b"base").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "base"]);
    add_scratch_commit(path);
    fs::write(path.join("unreferenced.txt"), b"never committed").unwrap();
    git(path, &["add", "unreferenced.txt"]);
    let orphan_tree = git(path, &["write-tree"]);
    assert!(
        test_support::git_command(path)
            .args(["cat-file", "-e", &format!("{orphan_tree}^{{tree}}")])
            .output()
            .unwrap()
            .status
            .success()
    );
    run_purge_and_finalize(path);
    assert!(
        object_exists(path, &orphan_tree),
        "the index's cache-tree entry must survive the purge"
    );
}

#[test]
fn alternate_object_survives_and_is_never_copied_into_the_borrower() {
    let directory = tempfile::tempdir().unwrap();
    let donor = directory.path().join("donor");
    let borrower = directory.path().join("borrower");
    init_repo(&donor);
    fs::write(donor.join("shared.txt"), b"borrowed content").unwrap();
    let blob = {
        let output = test_support::git_command(&donor)
            .args(["hash-object", "-w", "shared.txt"])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    init_repo(&borrower);
    let donor_objects = donor.join(".git").join("objects");
    fs::create_dir_all(borrower.join(".git/objects/info")).unwrap();
    fs::write(
        borrower.join(".git/objects/info/alternates"),
        format!("{}\n", donor_objects.display()),
    )
    .unwrap();
    let tree = {
        let mut command = test_support::git_command(&borrower);
        command.args(["mktree"]);
        command.stdin(std::process::Stdio::piped());
        command.stdout(std::process::Stdio::piped());
        let mut child = command.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("100644 blob {blob}\tshared.txt\n").as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let commit = {
        let output = test_support::git_command(&borrower)
            .args(["commit-tree", &tree, "-m", "borrowed"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&borrower, &["update-ref", "refs/heads/main", &commit]);
    git(&borrower, &["checkout", "-q", "main"]);
    add_scratch_commit(&borrower);
    run_purge_and_finalize(&borrower);
    assert!(object_exists(&borrower, &blob), "the alternate-only object must stay retrievable");
    let alternates_path = borrower.join(".git/objects/info/alternates");
    let saved = fs::read(&alternates_path).unwrap();
    fs::remove_file(&alternates_path).unwrap();
    let without_alternate = object_exists(&borrower, &blob);
    fs::write(&alternates_path, saved).unwrap();
    assert!(!without_alternate, "the borrower must not have copied the alternate's object locally");
}
