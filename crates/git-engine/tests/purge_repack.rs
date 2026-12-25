use std::fs;

use git_engine::history_purge::{
    finalize_history_purge, finalize_history_purge_with_publication, list_history_purges,
    purge_history,
};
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
