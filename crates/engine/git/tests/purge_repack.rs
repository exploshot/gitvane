use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use engine_git::history_purge::{
    finalize_history_purge, finalize_history_purge_with_publication, list_history_purges,
    purge_history,
};
use shared_errors::Error;
use shared_types::history_purge::{
    KeptPlace, PathMatcher, PruneEmpty, PurgeRequest, RefScope, SecretPattern,
};
use test_support::git;

const ENV: engine_git::GitEnvironmentPolicy = engine_git::GitEnvironmentPolicy::ScrubInherited;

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

fn add_base_commit(path: &std::path::Path) {
    fs::write(path.join("readme"), b"base").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "base"]);
}

fn purged_fixture(path: &std::path::Path) -> (String, String) {
    init_repo(path);
    add_base_commit(path);
    add_scratch_commit(path);
    let blob = git(path, &["rev-parse", "HEAD:scratch.txt"]);
    (purge_history(path, &scrub_request(), ENV).unwrap().purge_id, blob)
}

fn backup_refs(path: &std::path::Path) -> usize {
    git(path, &["for-each-ref", "refs/gitvane/purge"]).lines().count()
}

fn assert_fsck_is_clean(path: &std::path::Path) {
    let output =
        test_support::git_command(path).args(["fsck", "--full", "--no-dangling"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn dead_process_id() -> u32 {
    let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    child.id()
}

fn pack_modes(path: &std::path::Path) -> Vec<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::read_dir(path.join(".git/objects/pack"))
        .unwrap()
        .map(|entry| entry.unwrap().metadata().unwrap().permissions().mode() & 0o777)
        .collect()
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
    add_base_commit(path);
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
    add_base_commit(path);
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
    add_base_commit(path);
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
    add_base_commit(path);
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
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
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
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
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

#[test]
fn a_detached_head_of_a_bare_repository_survives_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    let bare = directory.path().join("bare.git");
    init_repo(&source);
    add_base_commit(&source);
    add_scratch_commit(&source);
    git(
        directory.path(),
        &["clone", "-q", "--bare", source.to_str().unwrap(), bare.to_str().unwrap()],
    );
    git(&bare, &["config", "user.name", "Fixture"]);
    git(&bare, &["config", "user.email", "fixture@example.test"]);
    let detached = git(&bare, &["commit-tree", "HEAD~1^{tree}", "-m", "detached"]);
    git(&bare, &["update-ref", "--no-deref", "HEAD", &detached]);
    run_purge_and_finalize(&bare);
    assert!(object_exists(&bare, &detached), "the detached HEAD must survive");
    assert_fsck_is_clean(&bare);
}

#[test]
fn state_files_naming_purged_content_do_not_block_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, blob) = purged_fixture(path);
    let old = git(path, &["for-each-ref", "--format=%(objectname)", "refs/gitvane/purge"]);
    fs::write(path.join(".git/ORIG_HEAD"), format!("{old}\n")).unwrap();
    fs::write(path.join(".git/FETCH_HEAD"), format!("{old}\t\tbranch 'x' of y\n")).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
    assert_fsck_is_clean(path);
}

#[test]
fn a_kept_pack_is_named_before_anything_is_removed_and_finalize_can_run_again() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    add_base_commit(path);
    add_scratch_commit(path);
    let blob = git(path, &["rev-parse", "HEAD:scratch.txt"]);
    git(path, &["repack", "-adq"]);
    let pack = fs::read_dir(path.join(".git/objects/pack"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|file| file.extension().is_some_and(|extension| extension == "pack"))
        .unwrap();
    let keep = pack.with_extension("keep");
    fs::write(&keep, b"").unwrap();
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
    let error = finalize_history_purge(path, &report.purge_id, ENV).unwrap_err().to_string();
    assert!(error.contains(pack.file_name().unwrap().to_str().unwrap()), "{error}");
    assert!(error.contains(".keep"), "{error}");
    assert_eq!(backup_refs(path), 1);
    assert!(object_exists(path, &blob));
    fs::remove_file(keep).unwrap();
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
    assert_fsck_is_clean(path);
}

#[test]
fn purged_content_in_an_alternate_is_refused_with_its_path_before_anything_is_removed() {
    let directory = tempfile::tempdir().unwrap();
    let donor = directory.path().join("donor");
    let borrower = directory.path().join("borrower");
    init_repo(&donor);
    fs::write(donor.join("scratch.txt"), b"scrub me").unwrap();
    git(&donor, &["hash-object", "-w", "scratch.txt"]);
    init_repo(&borrower);
    let objects = donor.join(".git/objects");
    fs::write(borrower.join(".git/objects/info/alternates"), format!("{}\n", objects.display()))
        .unwrap();
    add_base_commit(&borrower);
    add_scratch_commit(&borrower);
    let report = purge_history(&borrower, &scrub_request(), ENV).unwrap();
    let error = finalize_history_purge(&borrower, &report.purge_id, ENV).unwrap_err().to_string();
    assert!(error.contains(objects.to_str().unwrap()), "{error}");
    assert_eq!(backup_refs(&borrower), 1);
}

#[test]
fn purged_content_in_the_main_head_reflog_is_refused_from_a_linked_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    add_base_commit(path);
    let linked = path.join("linked");
    git(path, &["worktree", "add", "-q", linked.to_str().unwrap(), "-b", "linked-branch"]);
    add_scratch_commit(path);
    let blob = git(path, &["rev-parse", "HEAD:scratch.txt"]);
    let report = purge_history(&linked, &scrub_request(), ENV).unwrap();
    let error = finalize_history_purge(&linked, &report.purge_id, ENV).unwrap_err().to_string();
    assert!(error.contains("main checkout"), "{error}");
    assert_eq!(backup_refs(path), 1);
    assert!(object_exists(path, &blob));
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
}

#[test]
fn a_cancelled_finalize_changes_nothing_and_can_run_again() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, blob) = purged_fixture(path);
    let cancelled = || Err(Error::HistoryPurgePlanChanged);
    let at_checkpoint = finalize_history_purge_with_publication(
        path,
        &id,
        ENV,
        &|completed, total| if completed == total { cancelled() } else { Ok(()) },
        &|| Ok(()),
    );
    let at_publication =
        finalize_history_purge_with_publication(path, &id, ENV, &|_, _| Ok(()), &cancelled);
    for stopped in [at_checkpoint, at_publication] {
        assert!(matches!(stopped, Err(Error::HistoryPurgePlanChanged)), "{stopped:?}");
    }
    assert_eq!(backup_refs(path), 1);
    assert!(object_exists(path, &blob));
    assert!(!path.join(".git/gc.pid").exists());
    assert!(!path.join(".git/gc.pid.lock").exists());
    assert!(!path.join(format!(".git/gitvane/purges/{id}.finalizing")).exists());
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
}

#[test]
fn finalize_reports_progress_that_never_goes_back() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    let seen = std::cell::RefCell::new(Vec::new());
    let published = std::cell::Cell::new(false);
    finalize_history_purge_with_publication(
        path,
        &id,
        ENV,
        &|completed, total| {
            assert!(!published.get(), "no checkpoint after the first irreversible step");
            assert!(completed <= total);
            seen.borrow_mut().push(completed);
            Ok(())
        },
        &|| {
            published.set(true);
            Ok(())
        },
    )
    .unwrap();
    let seen = seen.into_inner();
    assert!(published.get());
    assert!(seen.len() >= 2, "{seen:?}");
    assert!(seen.is_sorted(), "{seen:?}");
}

#[test]
fn a_finalize_that_stopped_after_the_old_history_was_deleted_can_finish() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, blob) = purged_fixture(path);
    fs::write(path.join(format!(".git/gitvane/purges/{id}.finalizing")), format!("{id}\n{blob}\n"))
        .unwrap();
    let backup = git(path, &["for-each-ref", "--format=%(refname)", "refs/gitvane/purge"]);
    git(path, &["update-ref", "-d", &backup]);
    git(path, &["reflog", "expire", "--expire=now", "--expire-unreachable=now", "--all"]);
    git(path, &["gc", "-q", "--prune=now"]);
    assert!(!object_exists(path, &blob));
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(list_history_purges(path).unwrap().is_empty());
    assert_fsck_is_clean(path);
}

#[test]
fn a_split_index_keeps_its_staged_blob_through_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    git(path, &["update-index", "--split-index"]);
    fs::write(path.join("staged.txt"), b"staged only").unwrap();
    git(path, &["add", "staged.txt"]);
    let staged = git(path, &["rev-parse", ":staged.txt"]);
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(object_exists(path, &staged));
    assert_fsck_is_clean(path);
}

#[test]
fn a_sparse_checkout_with_a_sparse_index_stays_sparse_and_clean() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo(path);
    for folder in ["inside", "outside"] {
        fs::create_dir(path.join(folder)).unwrap();
        fs::write(path.join(folder).join("file"), folder).unwrap();
        git(path, &["add", folder]);
    }
    git(path, &["commit", "-qm", "base"]);
    add_scratch_commit(path);
    git(path, &["sparse-checkout", "set", "--cone", "--sparse-index", "inside"]);
    let outside = git(path, &["rev-parse", "HEAD:outside/file"]);
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
    assert!(git(path, &["ls-files", "-t"]).lines().any(|line| line == "S outside/file"));
    assert_eq!(git(path, &["status", "--porcelain", "--untracked-files=no"]), "");
    git(path, &["sparse-checkout", "reapply", "--sparse-index"]);
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
    assert!(object_exists(path, &outside));
    assert_fsck_is_clean(path);
}

#[test]
fn a_reflog_entry_naming_a_pruned_object_does_not_stop_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("repository");
    let with_git = &directory.path().join("with-git");
    init_repo(path);
    add_base_commit(path);
    git(path, &["branch", "side"]);
    add_scratch_commit(path);
    let report = purge_history(path, &scrub_request(), ENV).unwrap();
    let log = path.join(".git/logs/refs/heads/side");
    let recorded = fs::read_to_string(&log).unwrap();
    let base = git(path, &["rev-parse", "side"]);
    let pruned = "1".repeat(base.len());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let identity = format!("Fixture <fixture@example.test> {now} +0000");
    let zero = "0".repeat(base.len());
    fs::write(
        &log,
        format!("{zero} {pruned} {identity}\told\n{pruned} {base} {identity}\tback\n{recorded}"),
    )
    .unwrap();
    let copied =
        std::process::Command::new("cp").arg("-R").args([path, with_git]).status().unwrap();
    assert!(copied.success());
    git(with_git, &["gc", "-q", "--prune=now"]);
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
    let kept = fs::read(&log).unwrap();
    assert_eq!(kept, fs::read(with_git.join(".git/logs/refs/heads/side")).unwrap());
    let complaints = |checked: &std::path::Path| {
        let output = test_support::git_command(checked)
            .args(["fsck", "--full", "--no-dangling"])
            .output()
            .unwrap();
        String::from_utf8(output.stderr).unwrap()
    };
    let found = complaints(path);
    assert_eq!(found, complaints(with_git), "only what real git leaves behind as well");
    assert_eq!(found.lines().count(), 2, "{found}");
    assert!(found.lines().all(|line| line.ends_with(&pruned)), "{found}");
}

#[test]
fn the_new_pack_is_read_only_and_follows_core_shared_repository() {
    for (shared, expected) in
        [(None, None), (Some("0640"), Some(0o440)), (Some("all"), Some(0o444))]
    {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let (id, _) = purged_fixture(path);
        if let Some(shared) = shared {
            git(path, &["config", "core.sharedRepository", shared]);
        }
        finalize_history_purge(path, &id, ENV).unwrap();
        let modes = pack_modes(path);
        assert_eq!(modes.len(), 2, "one pack and its index");
        for mode in modes {
            assert_eq!(mode & 0o222, 0, "{mode:o}");
            if let Some(expected) = expected {
                assert_eq!(mode, expected, "{mode:o}");
            }
        }
    }
}

#[test]
fn a_gc_lock_being_taken_refuses_while_its_owner_lives_and_is_recovered_afterwards() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    let lock = path.join(".git/gc.pid.lock");
    fs::write(&lock, format!("{} {}", std::process::id(), local_hostname())).unwrap();
    let error = finalize_history_purge(path, &id, ENV).unwrap_err().to_string();
    assert!(error.contains("gc.pid.lock"), "{error}");
    assert!(lock.exists(), "a foreign lock must stay");
    fs::write(&lock, format!("{} {}", dead_process_id(), local_hostname())).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(!lock.exists());
}

#[test]
fn finalize_leaves_no_loose_copy_of_a_packed_object() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    assert!(!git(path, &["count-objects"]).starts_with("0 objects"));
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(git(path, &["count-objects"]).starts_with("0 objects"));
}

#[test]
fn a_leftover_reflog_of_a_deleted_branch_does_not_block_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, blob) = purged_fixture(path);
    let old = git(path, &["for-each-ref", "--format=%(objectname)", "refs/gitvane/purge"]);
    let zero = "0".repeat(old.len());
    fs::write(
        path.join(".git/logs/refs/heads/deleted"),
        format!("{zero} {old} Fixture <fixture@example.test> 1 +0000\tgone\n"),
    )
    .unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
}

fn assert_strict_fsck_is_clean(path: &Path) {
    let output = test_support::git_command(path).args(["fsck", "--full", "--strict"]).output();
    let output = output.unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn object_folder(path: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![path.join(".git/objects")];
    while let Some(entry) = pending.pop() {
        if entry.is_dir() {
            pending.extend(fs::read_dir(&entry).unwrap().map(|entry| entry.unwrap().path()));
            found.insert(entry, None);
        } else {
            let bytes = fs::read(&entry).unwrap();
            found.insert(entry, Some(bytes));
        }
    }
    assert!(found.len() > 2, "the objects folder must not be empty");
    found
}

fn assert_refused_untouched(path: &Path, from: &Path, id: &str, expected: &str) {
    let before = object_folder(path);
    let error = finalize_history_purge(from, id, ENV).unwrap_err().to_string();
    assert!(error.contains(expected), "expected {expected} in: {error}");
    assert!(before == object_folder(path), "a refused finalize must not change the objects");
    assert!(!path.join(format!(".git/gitvane/purges/{id}.finalizing")).exists());
}

fn age(path: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(13 * 60 * 60);
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            age(&entry.unwrap().path());
        }
    }
    fs::File::open(path).unwrap().set_modified(old).unwrap();
}

fn fetched_other_version(directory: &Path, path: &Path) -> (String, String) {
    let other = directory.join("other");
    init_repo(&other);
    add_base_commit(&other);
    fs::write(other.join("scratch.txt"), b"another version of the secret").unwrap();
    git(&other, &["add", "scratch.txt"]);
    git(&other, &["commit", "-qm", "other"]);
    git(path, &["fetch", "-q", other.to_str().unwrap(), "HEAD"]);
    (git(&other, &["rev-parse", "HEAD"]), git(&other, &["rev-parse", "HEAD:scratch.txt"]))
}

fn clean_commit(path: &Path, message: &str) -> String {
    git(path, &["commit-tree", "HEAD^{tree}", "-m", message])
}

fn bare_with_submodule_entry(directory: &Path, name: &str) -> PathBuf {
    let (source, bare) = (directory.join(format!("{name}-source")), directory.join(name));
    init_repo(&source);
    add_base_commit(&source);
    let commit = git(&source, &["rev-parse", "HEAD"]);
    git(&source, &["update-index", "--add", "--cacheinfo", &format!("160000,{commit},sub")]);
    git(&source, &["commit", "-qm", "submodule"]);
    let (from, to) = (source.to_str().unwrap(), bare.to_str().unwrap());
    git(directory, &["clone", "-q", "--bare", "--no-hardlinks", from, to]);
    bare
}

#[test]
fn own_objects_reached_through_another_path_are_never_taken_for_a_foreign_store() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    for name in ["relative", "link", "cycle"] {
        let bare = bare_with_submodule_entry(directory, name);
        let objects = bare.join("objects");
        let listed = match name {
            "relative" => "../objects".to_owned(),
            "link" => {
                let link = directory.join("link-to-objects");
                std::os::unix::fs::symlink(&objects, &link).unwrap();
                link.display().to_string()
            }
            _ => {
                let store = directory.join("store");
                fs::create_dir_all(store.join("info")).unwrap();
                fs::create_dir_all(store.join("pack")).unwrap();
                fs::write(store.join("info/alternates"), format!("{}\n", objects.display()))
                    .unwrap();
                store.display().to_string()
            }
        };
        git(&bare, &["repack", "-adq"]);
        fs::write(objects.join("info/alternates"), format!("{listed}\n")).unwrap();
        let mut request = scrub_request();
        request.paths = vec![PathMatcher::Exact { path: b"sub".to_vec() }];
        let report = purge_history(&bare, &request, ENV).unwrap();
        finalize_history_purge(&bare, &report.purge_id, ENV).unwrap();
        fs::remove_file(objects.join("info/alternates")).unwrap();
        assert_strict_fsck_is_clean(&bare);
        assert_eq!(git(&bare, &["show", "HEAD:readme"]), "base", "{name}");
    }
}

#[test]
fn a_repository_known_to_borrow_these_objects_is_named_and_nothing_is_removed() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let (path, other) = (directory.join("own"), directory.join("other"));
    let (id, _) = purged_fixture(&path);
    init_repo(&other);
    let alternates = |repository: &Path| repository.join("objects/info/alternates");
    let own_line = format!("{}\n", path.join(".git/objects").display());
    let other_line = format!("{}\n", other.join(".git/objects").display());
    fs::write(alternates(&path.join(".git")), other_line).unwrap();
    fs::write(alternates(&other.join(".git")), &own_line).unwrap();
    let named = fs::canonicalize(other.join(".git")).unwrap();
    assert_refused_untouched(&path, &path, &id, named.to_str().unwrap());
    fs::remove_file(alternates(&path.join(".git"))).unwrap();
    let submodule = path.join(".git/modules/group/sub");
    git(&path, &["init", "-q", "--bare", submodule.to_str().unwrap()]);
    fs::write(alternates(&submodule), &own_line).unwrap();
    assert_refused_untouched(&path, &path, &id, "modules/group/sub");
    fs::remove_file(alternates(&submodule)).unwrap();
    finalize_history_purge(&path, &id, ENV).unwrap();
    assert_strict_fsck_is_clean(&path);
}

#[test]
fn an_objects_folder_linked_into_another_repository_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let (path, other) = (directory.path().join("own"), directory.path().join("other"));
    let (id, _) = purged_fixture(&path);
    init_repo(&other);
    fs::remove_dir_all(other.join(".git/objects")).unwrap();
    fs::rename(path.join(".git/objects"), other.join(".git/objects")).unwrap();
    std::os::unix::fs::symlink(other.join(".git/objects"), path.join(".git/objects")).unwrap();
    let named = fs::canonicalize(other.join(".git")).unwrap();
    assert_refused_untouched(&path, &path, &id, named.to_str().unwrap());
}

#[test]
fn stale_temporary_files_and_the_leftovers_of_removed_packs_go_away() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    git(path, &["repack", "-dq"]);
    git(path, &["multi-pack-index", "write"]);
    let objects = path.join(".git/objects");
    fs::create_dir_all(objects.join("ab")).unwrap();
    fs::create_dir_all(objects.join("tmp_objdir-incoming-Ab12Cd/pack")).unwrap();
    let removed_pack = format!("pack/pack-{}", "a".repeat(40));
    let stale = [
        "tmp_object_git2_a1B2c3".to_owned(),
        "ab/tmp_obj_a1B2c3".to_owned(),
        "tmp_objdir-incoming-Ab12Cd/pack/tmp_pack_a1B2c3".to_owned(),
        "pack/tmp_pack_a1B2c3".to_owned(),
        "pack/pack_git2_a1B2c3".to_owned(),
        format!("pack/.tmp-1234-pack-{}.pack", "b".repeat(40)),
        format!("pack/pack-{}.pack", "c".repeat(40)),
    ];
    let derived = ["idx", "rev", "bitmap", "mtimes"].map(|name| format!("{removed_pack}.{name}"));
    let index_bitmap = format!("pack/multi-pack-index-{}.bitmap", "d".repeat(40));
    for file in stale.iter().chain(&derived).chain([&index_bitmap]) {
        fs::write(objects.join(file), b"scrub me").unwrap();
    }
    for file in &stale {
        age(&objects.join(file));
    }
    age(&objects.join("tmp_objdir-incoming-Ab12Cd"));
    finalize_history_purge(path, &id, ENV).unwrap();
    let left = object_folder(path);
    let is_info = |file: &Path| file.starts_with(objects.join("info"));
    let left: Vec<_> =
        left.iter().filter(|(file, bytes)| bytes.is_some() && !is_info(file)).collect();
    assert_eq!(left.len(), 2, "only the new pack and its index: {:?}", object_folder(path).keys());
    assert_strict_fsck_is_clean(path);
}

#[test]
fn a_temporary_file_that_may_be_in_use_is_named_and_stays() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, blob) = purged_fixture(path);
    let fetching = path.join(".git/objects/pack/tmp_pack_a1B2c3");
    fs::write(&fetching, b"scrub me").unwrap();
    assert_refused_untouched(path, path, &id, "tmp_pack_a1B2c3");
    age(&fetching);
    let abandoned = path.join(".git/objects/tmp_objdir-bundle-a1B2c3");
    fs::create_dir(&abandoned).unwrap();
    let owner = |process: u32| {
        fs::write(abandoned.join("owner"), format!("{process} {}", local_hostname())).unwrap();
    };
    owner(std::process::id());
    assert_refused_untouched(path, path, &id, "tmp_objdir-bundle-a1B2c3");
    owner(dead_process_id());
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(!fetching.exists());
    assert!(!abandoned.exists());
    assert!(!object_exists(path, &blob));
}

#[test]
fn a_lock_of_a_running_writer_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    for lock in ["objects/maintenance.lock", "index.lock"] {
        let lock_path = path.join(".git").join(lock);
        fs::write(&lock_path, b"").unwrap();
        assert_refused_untouched(path, path, &id, lock);
        fs::remove_file(lock_path).unwrap();
    }
    finalize_history_purge(path, &id, ENV).unwrap();
}

#[test]
fn another_version_held_only_by_a_disposable_root_is_removed() {
    for root in ["FETCH_HEAD", "ORIG_HEAD", "deleted branch", "replaced", "shallow"] {
        let directory = tempfile::tempdir().unwrap();
        let path = &directory.path().join("own");
        let (id, _) = purged_fixture(path);
        let (commit, blob) = fetched_other_version(directory.path(), path);
        let gitdir = path.join(".git");
        let log = gitdir.join("logs/refs/heads/deleted");
        if root != "FETCH_HEAD" {
            fs::remove_file(gitdir.join("FETCH_HEAD")).unwrap();
        }
        match root {
            "ORIG_HEAD" => fs::write(gitdir.join(root), format!("{commit}\n")).unwrap(),
            "deleted branch" => {
                let zero = "0".repeat(commit.len());
                let line = format!("{zero} {commit} Fixture <f@example.test> 1 +0000\tgone\n");
                fs::write(&log, line).unwrap();
            }
            "replaced" => {
                let replacement = clean_commit(path, "replacement");
                git(path, &["update-ref", &format!("refs/replace/{commit}"), &replacement]);
            }
            "shallow" => fs::write(gitdir.join(root), format!("{commit}\n")).unwrap(),
            _ => {}
        }
        assert!(object_exists(path, &blob));
        finalize_history_purge(path, &id, ENV).unwrap();
        assert!(!object_exists(path, &blob), "{root}");
        assert!(!log.exists());
        assert_strict_fsck_is_clean(path);
    }
}

#[test]
fn a_replaced_text_purge_drops_disposable_roots_it_cannot_examine() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    init_repo(path);
    add_scratch_commit(path);
    let request = text_request(SecretPattern::Literal { bytes: b"scrub".to_vec() });
    let report = purge_history(path, &request, ENV).unwrap();
    let (_, blob) = fetched_other_version(directory.path(), path);
    finalize_history_purge(path, &report.purge_id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
    assert_strict_fsck_is_clean(path);
}

#[test]
fn another_version_held_by_a_protected_root_is_refused_with_its_name() {
    for (root, expected) in [
        ("MERGE_HEAD", "MERGE_HEAD"),
        ("index", "the index of"),
        ("bisect", "refs/bisect/bad"),
        ("main HEAD reflog", "main checkout"),
        ("graft", "info/grafts"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = &directory.path().join("own");
        let linked = &directory.path().join("linked");
        init_repo(path);
        add_base_commit(path);
        git(path, &["worktree", "add", "-q", linked.to_str().unwrap(), "-b", "linked-branch"]);
        add_scratch_commit(path);
        let from = if root == "main HEAD reflog" { linked } else { path };
        let id = purge_history(from, &scrub_request(), ENV).unwrap().purge_id;
        let (commit, blob) = fetched_other_version(directory.path(), path);
        match root {
            "MERGE_HEAD" => {
                fs::write(path.join(".git/MERGE_HEAD"), format!("{commit}\n")).unwrap();
            }
            "index" => {
                let entry = format!("100644,{blob},scratch.txt");
                git(linked, &["update-index", "--add", "--cacheinfo", &entry]);
            }
            "bisect" => {
                git(linked, &["update-ref", "refs/bisect/bad", &commit]);
            }
            "main HEAD reflog" => {
                let branch = git(path, &["symbolic-ref", "HEAD"]);
                git(path, &["update-ref", "--no-deref", "HEAD", &commit]);
                git(path, &["symbolic-ref", "HEAD", &branch]);
            }
            _ => {
                let child = git(path, &["commit-tree", "HEAD^{tree}", "-p", &commit, "-m", "x"]);
                git(path, &["update-ref", "refs/heads/grafted", &child]);
                let shown = git(path, &["rev-parse", "HEAD"]);
                fs::write(path.join(".git/info/grafts"), format!("{child} {shown}\n")).unwrap();
            }
        }
        assert_refused_untouched(path, from, &id, expected);
        assert_eq!(backup_refs(path), 1, "{root}");
    }
}

fn keep_in_a_pack(directory: &Path, path: &Path, blob: &str) -> String {
    let list = directory.join("objects");
    fs::write(&list, format!("{blob}\n")).unwrap();
    let packed = test_support::git_command(path)
        .args(["pack-objects", "-q", ".git/objects/pack/pack"])
        .stdin(fs::File::open(&list).unwrap())
        .output()
        .unwrap();
    assert!(packed.status.success(), "{}", String::from_utf8_lossy(&packed.stderr));
    let name = format!("pack-{}", String::from_utf8(packed.stdout).unwrap().trim());
    fs::write(path.join(format!(".git/objects/pack/{name}.keep")), b"").unwrap();
    name
}

#[test]
fn another_version_in_a_kept_pack_is_refused_even_when_only_fetch_head_names_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    let (id, _) = purged_fixture(path);
    let (_, blob) = fetched_other_version(directory.path(), path);
    let name = keep_in_a_pack(directory.path(), path, &blob);
    assert_refused_untouched(path, path, &id, &name);
}

#[test]
fn references_of_every_worktree_keep_their_commits() {
    for finalizes_from_linked in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = &directory.path().join("own");
        let linked = &directory.path().join("linked");
        let second = &directory.path().join("second");
        init_repo(path);
        add_base_commit(path);
        for (worktree, branch) in [(linked, "one"), (second, "two")] {
            git(path, &["worktree", "add", "-q", worktree.to_str().unwrap(), "-b", branch]);
        }
        add_scratch_commit(path);
        let from = if finalizes_from_linked { linked } else { path };
        let id = purge_history(from, &scrub_request(), ENV).unwrap().purge_id;
        let mut held = Vec::new();
        for worktree in [path, linked, second] {
            for name in ["refs/bisect/good", "refs/worktree/kept", "refs/rewritten/onto"] {
                let commit = clean_commit(worktree, &format!("{name} {}", worktree.display()));
                git(worktree, &["update-ref", name, &commit]);
                held.push(commit);
            }
        }
        if finalizes_from_linked {
            assert_refused_untouched(path, from, &id, "main checkout");
            git(path, &["reflog", "expire", "--expire=now", "--expire-unreachable=now", "HEAD"]);
        }
        finalize_history_purge(from, &id, ENV).unwrap();
        assert_eq!(held.len(), 9);
        assert!(held.iter().all(|commit| object_exists(path, commit)));
        assert_strict_fsck_is_clean(path);
    }
}

fn leftover_reflog(path: &Path, name: &str, commit: &str) -> PathBuf {
    let log = path.join(".git/logs/refs/heads").join(name);
    let zero = "0".repeat(commit.len());
    fs::write(&log, format!("{zero} {commit} Fixture <fixture@example.test> 1 +0000\tgone\n"))
        .unwrap();
    log
}

fn commit_of_a_deleted_branch(path: &Path) -> String {
    git(path, &["checkout", "-q", "-b", "side"]);
    fs::write(path.join("extra"), b"work of a deleted branch").unwrap();
    git(path, &["add", "extra"]);
    git(path, &["commit", "-qm", "extra"]);
    let commit = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "-q", "-"]);
    git(path, &["branch", "-qD", "side"]);
    commit
}

fn text_request(pattern: SecretPattern) -> PurgeRequest {
    PurgeRequest { paths: Vec::new(), replace_text: vec![pattern], ..scrub_request() }
}

#[test]
fn a_regex_secret_in_another_file_does_not_survive_through_fetch_head() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    let other = &directory.path().join("other");
    for (repository, file) in [(path, "scratch.txt"), (other, "config.yml")] {
        init_repo(repository);
        add_base_commit(repository);
        fs::write(repository.join(file), format!("AKIA0123456789ABCDEF {file}")).unwrap();
        git(repository, &["add", file]);
        git(repository, &["commit", "-qm", file]);
    }
    let mut request = scrub_request();
    request.replace_text = vec![SecretPattern::Regex { pattern: b"AKIA[0-9A-Z]{16}".to_vec() }];
    let id = purge_history(path, &request, ENV).unwrap().purge_id;
    git(path, &["fetch", "-q", other.to_str().unwrap(), "HEAD"]);
    let blob = git(other, &["rev-parse", "HEAD:config.yml"]);
    assert!(object_exists(path, &blob));
    let clean = clean_commit(path, "only known content");
    fs::write(path.join(".git/ORIG_HEAD"), format!("{clean}\n")).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(!object_exists(path, &blob));
    assert!(object_exists(path, &clean));
    assert_strict_fsck_is_clean(path);
}

#[test]
fn a_leftover_reflog_keeps_its_commits_unless_they_hold_purged_content() {
    for resumes in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = &directory.path().join("own");
        let (id, blob) = purged_fixture(path);
        let kept = commit_of_a_deleted_branch(path);
        let old = git(path, &["for-each-ref", "--format=%(objectname)", "refs/gitvane/purge"]);
        let kept_log = leftover_reflog(path, "kept", &kept);
        let purged_log = leftover_reflog(path, "purged", &old);
        if resumes {
            let marker = path.join(format!(".git/gitvane/purges/{id}.finalizing"));
            let earlier = path.join(".git/logs/refs/heads/earlier");
            fs::write(marker, format!("{id}\n{blob}\n\"{}\"\n", earlier.display())).unwrap();
        }
        let removed = finalize_history_purge(path, &id, ENV).unwrap().removed_reflogs;
        assert_eq!(removed.len(), if resumes { 2 } else { 1 }, "{removed:?}");
        assert_eq!(removed.iter().any(|name| name.ends_with("heads/earlier")), resumes);
        assert!(removed[0].ends_with("logs/refs/heads/purged"), "{removed:?}");
        assert!(kept_log.exists() && !purged_log.exists());
        assert_eq!(git(path, &["show", &format!("{kept}:extra")]), "work of a deleted branch");
        assert!(!object_exists(path, &blob) && !object_exists(path, &old));
        assert_strict_fsck_is_clean(path);
    }
}

#[test]
fn a_leftover_reflog_a_text_purge_cannot_check_is_named_and_its_commits_stay() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    init_repo(path);
    add_base_commit(path);
    add_scratch_commit(path);
    let request = text_request(SecretPattern::Regex { pattern: b"scr[a-z]b".to_vec() });
    let id = purge_history(path, &request, ENV).unwrap().purge_id;
    let commit = commit_of_a_deleted_branch(path);
    leftover_reflog(path, "deleted", &commit);
    assert_refused_untouched(path, path, &id, "logs/refs/heads/deleted");
    let manifest = path.join(format!(".git/gitvane/purges/{id}.json"));
    let recorded = fs::read_to_string(&manifest).unwrap();
    let older = recorded.replace(",\"replacesText\":true", "");
    assert_ne!(older, recorded);
    fs::write(&manifest, older).unwrap();
    assert_refused_untouched(path, path, &id, "an older version made this purge");
    fs::write(&manifest, recorded).unwrap();
    git(path, &["branch", "rescued", &commit]);
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(object_exists(path, &commit));
    assert_strict_fsck_is_clean(path);
}

fn text_purged_fixture(path: &Path) -> (String, String) {
    init_repo(path);
    add_base_commit(path);
    add_scratch_commit(path);
    let blob = git(path, &["rev-parse", "HEAD:scratch.txt"]);
    let request = text_request(SecretPattern::Literal { bytes: b"scrub".to_vec() });
    (purge_history(path, &request, ENV).unwrap().purge_id, blob)
}

#[test]
fn unchecked_content_of_an_alternate_store_is_named_once_and_does_not_stop_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    let (id, blob) = text_purged_fixture(path);
    let store = directory.path().join("other/.git/objects");
    fs::write(path.join(".git/objects/info/alternates"), format!("{}\n", store.display())).unwrap();
    let (commit, unchecked) = fetched_other_version(directory.path(), path);
    fs::write(path.join(".git/ORIG_HEAD"), format!("{commit}\n")).unwrap();
    let kept = finalize_history_purge(path, &id, ENV).unwrap().kept_unchecked;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(
        ["FETCH_HEAD", "ORIG_HEAD"]
            .iter()
            .all(|named| { kept[0].sources.iter().any(|source| source == named) }),
        "{kept:?}"
    );
    assert_eq!(kept[0].place, KeptPlace::OtherRepository);
    assert!(kept[0].path.contains(store.to_str().unwrap()), "{kept:?}");
    assert!(!object_exists(path, &blob));
    assert!(object_exists(&directory.path().join("other"), &unchecked));
    assert_strict_fsck_is_clean(path);
}

#[test]
fn unchecked_content_from_the_remote_of_a_partial_clone_is_named_and_does_not_stop_finalize() {
    let directory = tempfile::tempdir().unwrap();
    let (server, path) = (&directory.path().join("server"), &directory.path().join("own"));
    init_repo(server);
    add_base_commit(server);
    fs::write(server.join("readme"), b"server").unwrap();
    git(server, &["commit", "-qam", "server"]);
    git(server, &["config", "uploadpack.allowFilter", "true"]);
    let url = format!("file://{}", server.display());
    let clone = ["clone", "-q", "--filter=blob:limit=1m", &url, path.to_str().unwrap()];
    git(directory.path(), &clone);
    let (id, blob) = text_purged_fixture(path);
    let fetched = commit_of_a_deleted_branch(server);
    git(server, &["update-ref", "refs/pull/5/head", &fetched]);
    git(path, &["fetch", "-q", "origin", "refs/pull/5/head"]);
    let kept = finalize_history_purge(path, &id, ENV).unwrap().kept_unchecked;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].sources, ["FETCH_HEAD"]);
    assert_eq!(kept[0].place, KeptPlace::PartialClonePack);
    let objects = git(path, &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"]);
    assert!(objects.lines().any(|oid| oid == git(server, &["rev-parse", "HEAD:readme"])));
    assert!(!objects.lines().any(|oid| oid == blob));
    assert_strict_fsck_is_clean(path);
}

#[test]
fn a_kept_pack_stops_a_text_purge_only_for_content_known_to_be_purged() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    let (id, blob) = text_purged_fixture(path);
    let purged = keep_in_a_pack(directory.path(), path, &blob);
    assert_refused_untouched(path, path, &id, &purged);
    fs::remove_file(path.join(format!(".git/objects/pack/{purged}.keep"))).unwrap();
    let (_, unchecked) = fetched_other_version(directory.path(), path);
    let name = keep_in_a_pack(directory.path(), path, &unchecked);
    let kept = finalize_history_purge(path, &id, ENV).unwrap().kept_unchecked;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].sources, ["FETCH_HEAD"]);
    assert_eq!(kept[0].place, KeptPlace::ProtectedPack);
    assert!(kept[0].path.contains(&name), "{kept:?}");
    assert!(!object_exists(path, &blob));
    assert!(object_exists(path, &unchecked));
    assert_strict_fsck_is_clean(path);
}

#[test]
fn a_missing_parent_does_not_stop_finalize_while_a_graft_hides_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    init_repo(path);
    add_base_commit(path);
    let root = git(path, &["rev-parse", "HEAD"]);
    fs::write(path.join("readme"), b"child").unwrap();
    git(path, &["commit", "-qam", "child"]);
    let child = git(path, &["rev-parse", "HEAD"]);
    add_scratch_commit(path);
    let grafts = path.join(".git/info/grafts");
    fs::write(&grafts, format!("{child}\n")).unwrap();
    let (shard, name) = root.split_at(2);
    fs::remove_file(path.join(".git/objects").join(shard).join(name)).unwrap();
    let id = purge_history(path, &scrub_request(), ENV).unwrap().purge_id;
    fs::remove_file(&grafts).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap_err();
    assert_eq!(backup_refs(path), 1);
    fs::write(&grafts, format!("{child}\n")).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert_eq!(git(path, &["rev-list", "HEAD"]), child);
    assert_strict_fsck_is_clean(path);
}

#[test]
fn an_unreadable_reference_or_worktree_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (id, _) = purged_fixture(path);
    git(path, &["update-ref", "refs/tags/shadowed", &clean_commit(path, "packed")]);
    git(path, &["pack-refs", "--all"]);
    let loose = path.join(".git/refs/tags/shadowed");
    fs::create_dir_all(loose.parent().unwrap()).unwrap();
    for content in ["", "not an object id\n"] {
        fs::write(&loose, content).unwrap();
        assert_refused_untouched(path, path, &id, "refs/tags/shadowed");
    }
    fs::remove_file(&loose).unwrap();
    let packed = path.join(".git/packed-refs");
    let readable = fs::read(&packed).unwrap();
    fs::write(&packed, [readable.as_slice(), b"not an object id\n"].concat()).unwrap();
    assert_refused_untouched(path, path, &id, "packed references");
    fs::write(&packed, &readable).unwrap();
    let ghost = path.join(".git/worktrees/ghost");
    fs::create_dir_all(&ghost).unwrap();
    fs::copy(path.join(".git/index"), ghost.join("index")).unwrap();
    assert_refused_untouched(path, path, &id, "worktrees/ghost");
    fs::remove_dir_all(ghost).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert_strict_fsck_is_clean(path);
}

#[test]
fn reflogs_behind_a_linked_logs_folder_still_protect_their_commits() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    let (id, _) = purged_fixture(path);
    let kept = clean_commit(path, "only in the reflog");
    let head = git(path, &["rev-parse", "HEAD"]);
    git(path, &["update-ref", "--create-reflog", "refs/heads/side", &kept]);
    git(path, &["update-ref", "refs/heads/side", &head]);
    let moved = directory.path().join("moved-logs");
    fs::rename(path.join(".git/logs/refs"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, path.join(".git/logs/refs")).unwrap();
    finalize_history_purge(path, &id, ENV).unwrap();
    assert!(object_exists(path, &kept));
    assert_strict_fsck_is_clean(path);
}

#[test]
fn a_bundle_of_all_references_leaves_out_the_backups_of_a_purge() {
    let directory = tempfile::tempdir().unwrap();
    let path = &directory.path().join("own");
    let (_, blob) = purged_fixture(path);
    assert_eq!(backup_refs(path), 1);
    let file = directory.path().join("all.bundle");
    let request = shared_types::BundleCreateRequest {
        file: file.to_str().unwrap().to_owned(),
        revisions: Vec::new(),
        all: true,
    };
    engine_git::bundle_create(path.to_str().unwrap(), &request, ENV).unwrap();
    let heads = git(path, &["bundle", "list-heads", file.to_str().unwrap()]);
    assert!(heads.contains("refs/heads/"), "{heads}");
    assert!(!heads.contains("refs/gitvane/"), "{heads}");
    let clone = directory.path().join("clone");
    git(directory.path(), &["clone", "-q", file.to_str().unwrap(), clone.to_str().unwrap()]);
    assert!(!object_exists(&clone, &blob));
}
