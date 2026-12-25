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
