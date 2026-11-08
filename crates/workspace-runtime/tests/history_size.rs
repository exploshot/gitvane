use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use shared_types::repository_insights::{
    HistorySizeOutcome, HistorySizeUnavailable, SIZE_INSIGHT_LIMIT,
};
use std::path::Path;
use workspace_runtime::history_size::audit;
use workspace_runtime::reads::{ReadOperation, ReadResult};

fn add(repo: &git2::Repository, path: &str, bytes: &[u8]) {
    let file = repo.workdir().unwrap().join(path);
    std::fs::write(&file, bytes).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn remove(repo: &git2::Repository, path: &str) {
    std::fs::remove_file(repo.workdir().unwrap().join(path)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn commit(repo: &git2::Repository, message: &str) -> git2::Oid {
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
}

fn unattached_commit(repo: &git2::Repository, message: &str) -> git2::Oid {
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    repo.commit(None, &signature, &signature, message, &tree, &[]).unwrap()
}

fn ready(outcome: HistorySizeOutcome) -> shared_types::repository_insights::HistorySizeReport {
    match outcome {
        HistorySizeOutcome::Ready(report) => report,
        HistorySizeOutcome::Unavailable { reason } => panic!("unexpected unavailable: {reason:?}"),
    }
}

#[test]
fn known_blob_sizes_rank_with_first_last_and_head_membership() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "small.bin", b"abc");
    add(&repo, "large.bin", b"12345678");
    let first = commit(&repo, "first");
    add(&repo, "old.bin", b"123456");
    commit(&repo, "second");
    remove(&repo, "old.bin");
    add(&repo, "big.bin", b"123456789012");
    let last = commit(&repo, "third");

    let outcome =
        audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap();
    let report = ready(outcome);
    let head = repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    assert!(!head.is_empty());
    assert!(report.blobs.len() >= head.len());
    assert_eq!(
        report.blobs.iter().map(|blob| blob.path.as_str()).collect::<Vec<_>>(),
        ["big.bin", "large.bin", "old.bin", "small.bin"]
    );
    assert_eq!(report.blobs.iter().map(|blob| blob.size_bytes).collect::<Vec<_>>(), [12, 8, 6, 3]);
    assert_eq!(report.blobs[1].first_commit, first.to_string());
    assert_eq!(report.blobs[1].last_commit, last.to_string());
    assert!(report.blobs[1].at_head);
    assert!(report.blobs[1].retained_at_head);
    assert!(!report.blobs[2].at_head);
    assert!(!report.blobs[2].retained_at_head);
    assert_eq!(report.estimated_reclaimable_bytes, 6);
}

#[test]
fn head_retained_history_blobs_pass_indexed_history_response_validation() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "head.bin", b"retained");
    commit(&repo, "head retained blob");
    add(&repo, "old.bin", b"reclaim");
    commit(&repo, "old blob");
    remove(&repo, "old.bin");
    commit(&repo, "remove old blob");

    let outcome =
        audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap();
    let report = ready(outcome);
    assert!(report.blobs.len() >= 2);
    assert_eq!(report.estimated_reclaimable_bytes, 7);
    let result =
        workspace_runtime::reads::ReadResult::HistorySize(HistorySizeOutcome::Ready(report));
    assert!(
        result
            .validate_indexed_history(&workspace_runtime::reads::ReadOperation::HistorySize {
                scope: RefScope::All,
            })
            .is_ok()
    );
}

#[test]
fn scoped_audit_checks_blob_path_membership_in_the_head_tree() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "shared.bin", b"same blob");
    let scanned = commit(&repo, "scanned");
    add(&repo, "head-only.bin", b"head");
    commit(&repo, "head");
    repo.reference("refs/custom/audit", scanned, false, "fixture ref").unwrap();

    let scope = RefScope::Explicit { refs: vec!["refs/custom/audit".to_owned()] };
    let report =
        ready(audit(directory.path().to_str().unwrap(), &scope, None, &|| Ok(())).unwrap());
    let shared_rows: Vec<_> =
        report.blobs.iter().filter(|blob| blob.path == "shared.bin").collect();
    assert!(!shared_rows.is_empty());
    assert!(shared_rows.iter().all(|blob| blob.at_head));
    assert!(shared_rows.iter().all(|blob| blob.retained_at_head));
}

#[test]
fn scoped_audit_validates_blob_retained_under_another_head_path() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "old.bin", b"shared retained blob");
    let scoped = commit(&repo, "scoped path");
    remove(&repo, "old.bin");
    add(&repo, "new.bin", b"shared retained blob");
    commit(&repo, "head path");
    repo.reference("refs/custom/audit", scoped, false, "fixture ref").unwrap();

    let scope = RefScope::Explicit { refs: vec!["refs/custom/audit".to_owned()] };
    let report =
        ready(audit(directory.path().to_str().unwrap(), &scope, None, &|| Ok(())).unwrap());
    assert_eq!(report.blobs.len(), 1);
    assert_eq!(report.blobs[0].path, "old.bin");
    assert!(!report.blobs[0].at_head);
    assert!(report.blobs[0].retained_at_head);
    assert_eq!(report.estimated_reclaimable_bytes, 0);
    let request = ReadOperation::HistorySize { scope };
    let result = ReadResult::HistorySize(HistorySizeOutcome::Ready(report.clone()));
    assert!(result.validate_indexed_history(&request).is_ok());

    let mut forged = report;
    forged.blobs[0].retained_at_head = false;
    let invalid = ReadResult::HistorySize(HistorySizeOutcome::Ready(forged));
    assert!(invalid.validate_indexed_history(&request).is_err());
}

#[test]
fn reclaimable_bytes_exclude_blobs_retained_at_another_head_path() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "removed.bin", b"shared retained blob");
    commit(&repo, "removed path");
    remove(&repo, "removed.bin");
    add(&repo, "retained.bin", b"shared retained blob");
    commit(&repo, "retained under another path");

    let report =
        ready(audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap());
    let removed_rows: Vec<_> =
        report.blobs.iter().filter(|blob| blob.path == "removed.bin").collect();
    let retained_rows: Vec<_> =
        report.blobs.iter().filter(|blob| blob.path == "retained.bin").collect();
    assert!(!removed_rows.is_empty());
    assert!(!retained_rows.is_empty());
    assert_eq!(removed_rows[0].oid, retained_rows[0].oid);
    assert!(removed_rows[0].retained_at_head);
    assert!(retained_rows[0].retained_at_head);
    assert_eq!(report.estimated_reclaimable_bytes, 0);
}

#[test]
fn cache_snapshot_changes_when_history_gains_a_larger_blob() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "first.bin", b"1234");
    commit(&repo, "first");
    let cache_directory = tempfile::tempdir().unwrap();
    let cache = cache_engine(&cache_directory);
    let path = directory.path().to_str().unwrap();
    let before = ready(audit(path, &RefScope::All, Some(&cache), &|| Ok(())).unwrap());
    add(&repo, "second.bin", b"12345678");
    commit(&repo, "second");
    let after = ready(audit(path, &RefScope::All, Some(&cache), &|| Ok(())).unwrap());
    assert!(
        after.blobs.len() >= repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap().len()
    );
    assert_ne!(after.snapshot, before.snapshot);
    assert_eq!(after.blobs[0].path, "second.bin");
}

#[test]
fn reachable_history_includes_stash_and_notes_refs() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "head.bin", b"a");
    commit(&repo, "head");
    add(&repo, "stash.bin", b"12345678");
    let stash = unattached_commit(&repo, "stash");
    repo.reference("refs/stash", stash, false, "fixture stash").unwrap();
    remove(&repo, "stash.bin");
    add(&repo, "note.bin", b"123456789");
    let note = unattached_commit(&repo, "note");
    repo.reference("refs/notes/fixture", note, false, "fixture note").unwrap();

    let path = directory.path().to_str().unwrap();
    let report = ready(audit(path, &RefScope::All, None, &|| Ok(())).unwrap());
    assert!(report.blobs.len() >= 3);
    assert!(report.blobs.iter().any(|blob| blob.path == "stash.bin" && blob.oid.len() == 40));
    assert!(report.blobs.iter().any(|blob| blob.path == "note.bin" && blob.oid.len() == 40));
    assert_eq!(report.blobs[0].path, "note.bin");
    assert_eq!(report.blobs[1].path, "stash.bin");

    repo.find_reference("refs/notes/fixture").unwrap().delete().unwrap();
    let changed = ready(audit(path, &RefScope::All, None, &|| Ok(())).unwrap());
    assert!(changed.blobs.len() >= 2);
    assert_ne!(changed.snapshot, report.snapshot);
    assert!(!changed.blobs.iter().any(|blob| blob.path == "note.bin"));
}

#[test]
fn audit_uses_the_same_default_and_explicit_refs_as_purge() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "local.bin", b"a");
    commit(&repo, "local");
    add(&repo, "remote.bin", b"remote bytes");
    let remote = unattached_commit(&repo, "remote only");
    repo.reference("refs/remotes/origin/only", remote, false, "fixture remote").unwrap();
    remove(&repo, "remote.bin");
    add(&repo, "custom.bin", b"custom bytes");
    let custom = unattached_commit(&repo, "custom only");
    repo.reference("refs/custom/only", custom, false, "fixture custom").unwrap();
    remove(&repo, "custom.bin");

    let path = directory.path().to_str().unwrap();
    let cache_directory = tempfile::tempdir().unwrap();
    let cache = cache_engine(&cache_directory);
    let default = ready(audit(path, &RefScope::All, Some(&cache), &|| Ok(())).unwrap());
    assert_eq!(default.blobs.len(), 1);
    assert_eq!(default.blobs[0].path, "local.bin");

    let remote_scope = RefScope::Explicit { refs: vec!["refs/remotes/origin/only".to_owned()] };
    let remote_report = ready(audit(path, &remote_scope, Some(&cache), &|| Ok(())).unwrap());
    assert_eq!(remote_report.blobs.len(), 2);
    assert!(remote_report.blobs.iter().any(|blob| blob.path == "remote.bin"));
    assert_ne!(remote_report.snapshot, default.snapshot);

    let custom_scope = RefScope::Explicit { refs: vec!["refs/custom/only".to_owned()] };
    let custom_report = ready(audit(path, &custom_scope, Some(&cache), &|| Ok(())).unwrap());
    assert_eq!(custom_report.blobs.len(), 2);
    assert!(custom_report.blobs.iter().any(|blob| blob.path == "custom.bin"));
    assert_ne!(custom_report.snapshot, remote_report.snapshot);

    let mut request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"remote.bin".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let default_preview = git_engine::history_purge::purge_history(
        directory.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(default_preview, Err(shared_errors::Error::HistoryPurgeRefused { .. })));
    request.refs = remote_scope;
    let explicit_preview = git_engine::history_purge::purge_history(
        directory.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(explicit_preview.is_ok());
}

#[test]
fn detached_linked_worktree_history_is_included_or_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let main_path = directory.path().join("main");
    let linked_path = directory.path().join("linked");
    let repo = git2::Repository::init(&main_path).unwrap();
    add(&repo, "head.bin", b"a");
    commit(&repo, "head");
    add(&repo, "detached.bin", b"123456789");
    let detached = unattached_commit(&repo, "detached");
    repo.worktree("linked", &linked_path, None).unwrap();
    let linked = git2::Repository::open(&linked_path).unwrap();
    linked.set_head_detached(detached).unwrap();

    let path = main_path.to_str().unwrap();
    let cache_directory = tempfile::tempdir().unwrap();
    let cache = cache_engine(&cache_directory);
    let report = ready(audit(path, &RefScope::All, Some(&cache), &|| Ok(())).unwrap());
    assert!(report.blobs.len() >= 2);
    assert!(report.blobs.iter().any(|blob| blob.path == "detached.bin"));

    std::fs::remove_dir_all(&linked_path).unwrap();
    let outcome = audit(path, &RefScope::All, Some(&cache), &|| Ok(())).unwrap();
    assert_eq!(
        outcome,
        HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Repository }
    );
}

#[test]
fn ranking_keeps_only_the_largest_bounded_set() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    for index in 0..=SIZE_INSIGHT_LIMIT {
        add(&repo, &format!("file-{index:02}.bin"), &vec![b'x'; index + 1]);
    }
    commit(&repo, "many blobs");
    let report =
        ready(audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap());
    let head = repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    assert!(head.len() > SIZE_INSIGHT_LIMIT);
    assert_eq!(report.blobs.len(), SIZE_INSIGHT_LIMIT);
    assert_eq!(report.blobs[0].size_bytes, (SIZE_INSIGHT_LIMIT + 1) as u64);
}

#[test]
fn unborn_head_is_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    git2::Repository::init(directory.path()).unwrap();
    let outcome =
        audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap();
    assert_eq!(outcome, HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Head });
}

#[test]
fn missing_repository_is_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing");
    let outcome = audit(missing.to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap();
    assert_eq!(
        outcome,
        HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Repository }
    );
}

#[test]
fn unrepresentable_history_path_is_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "line\nbreak.bin", b"value");
    commit(&repo, "path with newline");
    let outcome =
        audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap();
    assert_eq!(outcome, HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Path });
}

#[cfg(unix)]
#[test]
fn backslash_history_path_is_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "back\\slash.bin", b"value");
    commit(&repo, "path with backslash");
    let outcome =
        audit(directory.path().to_str().unwrap(), &RefScope::All, None, &|| Ok(())).unwrap();
    assert_eq!(outcome, HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Path });
}

#[test]
fn untrusted_history_size_paths_cannot_escape_the_repository() {
    let report = shared_types::repository_insights::HistorySizeReport {
        schema_version: shared_types::repository_insights::SIZE_INSIGHT_SCHEMA_VERSION,
        snapshot: "a".repeat(64),
        blobs: vec![shared_types::repository_insights::LargeHistoryBlob {
            path: "../escape".to_owned(),
            oid: "b".repeat(40),
            size_bytes: 8,
            first_commit: "c".repeat(40),
            last_commit: "d".repeat(40),
            at_head: false,
            retained_at_head: false,
        }],
        estimated_reclaimable_bytes: 8,
    };
    assert!(!report.blobs.is_empty());
    let result = ReadResult::HistorySize(HistorySizeOutcome::Ready(report));
    assert!(
        result
            .validate_indexed_history(&ReadOperation::HistorySize { scope: RefScope::All })
            .is_err()
    );
}

fn cache_engine(directory: &tempfile::TempDir) -> store::engine::Engine {
    let path = directory.path().join("cache.engine.redb");
    store::engine::Engine::open(&path, store::engine::DEFAULT_COMMIT_LIMITS).unwrap()
}
