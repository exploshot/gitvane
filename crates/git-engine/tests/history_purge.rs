use std::{cell::Cell, fs, io::Write, os::unix::fs::symlink, path::Path, process::Command};

use git2::{ObjectType, Repository};

use git_engine::history_purge::{
    finalize_history_purge, list_history_purges, purge_history, purge_history_with_checkpoint,
    purge_history_with_publication, purge_history_with_visit_observer, undo_history_purge,
};
use shared_errors::Error;
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope, SecretPattern};
use test_support::git;

const DEEP_LINEAR_HISTORY: usize = 8_192;
const DEEP_PURGE_STACK_BYTES: &str = "262144";

#[test]
fn purge_refuses_a_ref_added_after_the_confirmed_preview() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("readme"), b"safe").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "safe"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    let original_head = git(path, &["rev-parse", "HEAD"]);
    let mut request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let preview =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    git(path, &["branch", "new-branch"]);
    request.dry_run = false;
    request.expected_plan_fingerprint = preview.plan_fingerprint;

    let result = purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited);

    assert!(matches!(result, Err(Error::HistoryPurgePlanChanged)));
    assert_eq!(git(path, &["rev-parse", "HEAD"]), original_head);
    assert_eq!(git(path, &["rev-parse", "new-branch"]), original_head);
}

#[test]
fn purge_accepts_the_unchanged_preview_plan() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("readme"), b"safe").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "safe"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    let mut request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let preview =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    request.dry_run = false;
    request.expected_plan_fingerprint = preview.plan_fingerprint.clone();

    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();

    assert_eq!(report.plan_fingerprint, preview.plan_fingerprint);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "readme");
}

#[test]
fn purge_refuses_a_ref_moved_at_publication_after_the_confirmed_preview() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("readme"), b"safe").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "safe"]);
    let previous_head = git(path, &["rev-parse", "HEAD"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    let original_head = git(path, &["rev-parse", "HEAD"]);
    let branch = git(path, &["symbolic-ref", "HEAD"]);
    let mut request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let preview =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    request.dry_run = false;
    request.expected_plan_fingerprint = preview.plan_fingerprint;

    let result = purge_history_with_publication(
        path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_, _| Ok(()),
        &|| {
            git(path, &["update-ref", &branch, &previous_head]);
            Ok(())
        },
    );

    assert!(matches!(result, Err(Error::HistoryPurgePlanChanged)));
    assert_ne!(previous_head, original_head);
    assert_eq!(git(path, &["rev-parse", "HEAD"]), previous_head);
}

#[test]
fn atomic_publication_contract_is_registered() {
    let integration = include_str!("git-engine/main.rs");
    let registration = "#[path = \"../atomic_publication_contract.rs\"]";
    assert_eq!(integration.matches(registration).count(), 1);
    assert!(integration.contains("mod atomic_publication_contract;"));
}

#[test]
fn deep_linear_history_rewrites_without_recursive_parent_calls() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "history_purge::deep_linear_history_worker", "--nocapture"])
        .env("GV_DEEP_PURGE_WORKER", "1")
        .env("RUST_MIN_STACK", DEEP_PURGE_STACK_BYTES)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn deep_linear_history_worker() {
    if std::env::var("GV_DEEP_PURGE_WORKER").as_deref() != Ok("1") {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let blob = repo.blob(b"secret").unwrap();
    let mut tree_builder = repo.treebuilder(None).unwrap();
    tree_builder.insert("secret", blob, 0o100644).unwrap();
    let tree = tree_builder.write().unwrap();
    let odb = repo.odb().unwrap();
    let mut parent = None;
    for index in 0..DEEP_LINEAR_HISTORY {
        let parent_line = parent.map_or(String::new(), |oid| format!("parent {oid}\n"));
        let raw = format!(
            "tree {tree}\n{parent_line}author Fixture <fixture@example.test> {index} +0000\ncommitter Fixture <fixture@example.test> {index} +0000\n\ncommit {index}\n"
        );
        parent = Some(odb.write(ObjectType::Commit, raw.as_bytes()).unwrap());
    }
    let tip = parent.unwrap();
    repo.reference("refs/heads/main", tip, true, "fixture").unwrap();
    repo.set_head("refs/heads/main").unwrap();
    fs::write(directory.path().join("secret"), b"secret").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("secret")).unwrap();
    index.write().unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"secret".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Keep,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let scanned = Cell::new(0);
    let report = purge_history_with_checkpoint(
        directory.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|completed, total| {
            assert_eq!(total, DEEP_LINEAR_HISTORY);
            scanned.set(completed);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(scanned.get(), DEEP_LINEAR_HISTORY);
    assert_eq!(report.commits_scanned, DEEP_LINEAR_HISTORY);
    assert_eq!(report.commits_rewritten, DEEP_LINEAR_HISTORY);
    assert_eq!(git(directory.path(), &["ls-tree", "-r", "--name-only", "HEAD"]), "");
}

#[test]
fn purge_refuses_a_path_unmatched_by_every_commit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("readme"), b"safe").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "safe"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"absent".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Keep,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };

    let result = purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited);

    assert!(matches!(result, Err(Error::HistoryPurgeRefused { .. })));
}

#[test]
fn root_secret_is_removed_and_undo_restores_the_original_ref() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    fs::write(path.join("readme"), b"safe").unwrap();
    git(path, &["add", "readme"]);
    git(path, &["commit", "-qm", "safe"]);
    let old_head = git(path, &["rev-parse", "HEAD"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(report.commits_scanned >= 2);
    assert!(report.commits_rewritten >= 1);
    assert_eq!(report.commits_dropped, 1);
    let tree = git(path, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert_eq!(tree, "readme");
    let backup = &report.refs_updated[0].backup_ref;
    assert_eq!(git(path, &["rev-parse", backup]), old_head);
    undo_history_purge(path, &report.purge_id, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(git(path, &["rev-parse", "HEAD"]), old_head);
}

#[test]
fn exact_path_matching_a_tree_removes_every_blob_beneath_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::create_dir_all(path.join("docs/handovers/archive")).unwrap();
    fs::write(path.join("docs/handovers/one.md"), b"first").unwrap();
    fs::write(path.join("docs/handovers/archive/two.md"), b"second").unwrap();
    fs::write(path.join("docs/readme.md"), b"keep").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-qm", "fixture"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"docs/handovers".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };

    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();

    assert_eq!(report.blobs_removed, 2);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "docs/readme.md");
}

#[test]
fn dry_run_and_cancel_leave_refs_unchanged_and_literal_redaction_removes_secret() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("kept.txt"), b"token=abc123").unwrap();
    git(path, &["add", "kept.txt"]);
    git(path, &["commit", "-qm", "secret"]);
    let old_head = git(path, &["rev-parse", "HEAD"]);
    let mut request = PurgeRequest {
        paths: Vec::new(),
        refs: RefScope::All,
        replace_text: vec![SecretPattern::Literal { bytes: b"abc123".to_vec() }],
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let preview =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(preview.commits_scanned, 1);
    assert_eq!(preview.blobs_redacted, 1);
    assert_eq!(git(path, &["rev-parse", "HEAD"]), old_head);
    request.dry_run = false;
    let cancelled = purge_history_with_checkpoint(
        path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|done, total| {
            if done == total {
                Err(Error::HistoryPurgeRefused { reason: "cancelled".to_owned() })
            } else {
                Ok(())
            }
        },
    );
    assert!(cancelled.is_err());
    assert_eq!(git(path, &["rev-parse", "HEAD"]), old_head);
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.blobs_redacted, 1);
    assert_eq!(git(path, &["show", "HEAD:kept.txt"]), "token=***REMOVED***");
}

#[test]
fn saved_manifest_omits_literal_and_regex_secret_patterns() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("kept.txt"), b"token=abc123").unwrap();
    git(path, &["add", "kept.txt"]);
    git(path, &["commit", "-qm", "secret"]);
    let request = PurgeRequest {
        paths: Vec::new(),
        refs: RefScope::All,
        replace_text: vec![
            SecretPattern::Literal { bytes: b"abc123".to_vec() },
            SecretPattern::Regex { pattern: b"abc[0-9]+".to_vec() },
        ],
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };

    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let manifest_path = path.join(".git/gitvane/purges").join(format!("{}.json", report.purge_id));
    let manifest: shared_types::history_purge::PurgeManifest =
        serde_json::from_slice(&fs::read(manifest_path).unwrap()).unwrap();
    assert!(manifest.request.replace_text.is_empty());
    assert_eq!(git(path, &["show", "HEAD:kept.txt"]), "token=***REMOVED***");
}

#[test]
fn untouched_branch_keeps_oid_and_undo_refuses_a_moved_ref() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe.txt"), b"safe").unwrap();
    git(path, &["add", "safe.txt"]);
    git(path, &["commit", "-qm", "safe"]);
    git(path, &["branch", "safe"]);
    let safe_oid = git(path, &["rev-parse", "refs/heads/safe"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(git(path, &["rev-parse", "refs/heads/safe"]), safe_oid);
    assert_eq!(report.refs_updated.len(), 1);
    fs::write(path.join("later.txt"), b"later").unwrap();
    git(path, &["add", "later.txt"]);
    git(path, &["commit", "-qm", "later"]);
    let error = undo_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::HistoryPurgeRefMoved { .. }));
    assert_eq!(git(path, &["rev-parse", "refs/heads/safe"]), safe_oid);
}

#[test]
fn regex_and_glob_remove_matching_content_across_directories() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::create_dir_all(path.join("nested")).unwrap();
    fs::write(path.join("nested/key.pem"), b"key").unwrap();
    fs::write(path.join("nested/kept.txt"), b"token=abc123").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-qm", "contents"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Glob { pattern: b"*.pem".to_vec() }],
        refs: RefScope::All,
        replace_text: vec![SecretPattern::Regex { pattern: b"abc[0-9]+".to_vec() }],
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.blobs_removed, 1);
    assert_eq!(report.blobs_redacted, 1);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "nested/kept.txt");
    assert_eq!(git(path, &["show", "HEAD:nested/kept.txt"]), "token=***REMOVED***");
}

#[cfg(unix)]
#[test]
fn non_utf8_path_is_removed_without_lossy_conversion() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    let raw_path = b"secret-\xff";
    fs::write(path.join(OsStr::from_bytes(raw_path)), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: raw_path.to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.blobs_removed, 1);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "safe");
}

#[test]
fn rewritten_trees_match_stock_filter_branch_for_linear_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"base").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "base"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    fs::write(path.join("safe"), b"changed").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "changed"]);
    let affected = git(path, &["log", "--format=%H", "--", ".env"]);
    assert!(!affected.is_empty());
    let other = tempfile::tempdir().unwrap();
    let oracle = other.path().join("oracle");
    git(path, &["clone", "-q", "--no-hardlinks", path.to_str().unwrap(), oracle.to_str().unwrap()]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(report.commits_rewritten > 0);
    git(
        &oracle,
        &[
            "filter-branch",
            "-f",
            "--index-filter",
            "git rm -r --cached --ignore-unmatch -- .env",
            "--prune-empty",
            "--tag-name-filter",
            "cat",
            "--",
            "--all",
        ],
    );
    assert_eq!(
        git(path, &["log", "--format=%T", "HEAD"]),
        git(&oracle, &["log", "--format=%T", "HEAD"])
    );
    assert!(git(path, &["log", "--format=%H", "HEAD", "--", ".env"]).is_empty());
}

#[test]
fn dirty_worktree_is_refused_and_finalize_prunes_the_old_blob() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let blob = git(path, &["rev-parse", "HEAD:.env"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    fs::write(path.join("safe"), b"dirty").unwrap();
    assert!(matches!(
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::HistoryPurgeRefused { .. })
    ));
    fs::write(path.join("safe"), b"safe").unwrap();
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.blobs_removed, 1);
    assert!(path.join(".env").exists());
    finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let output =
        Command::new("git").arg("-C").arg(path).args(["cat-file", "-e", &blob]).output().unwrap();
    assert!(!output.status.success());
}

#[test]
fn shallow_clone_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q"]);
    git(&source, &["config", "user.name", "Fixture"]);
    git(&source, &["config", "user.email", "fixture@example.test"]);
    fs::write(source.join("safe"), b"safe").unwrap();
    git(&source, &["add", "safe"]);
    git(&source, &["commit", "-qm", "base"]);
    fs::write(source.join(".env"), b"secret").unwrap();
    git(&source, &["add", ".env"]);
    git(&source, &["commit", "-qm", "secret"]);
    let shallow = directory.path().join("shallow");
    let source_url = format!("file://{}", source.display());
    git(directory.path(), &["clone", "-q", "--depth=1", &source_url, shallow.to_str().unwrap()]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    assert!(matches!(
        purge_history(&shallow, &request, git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::HistoryPurgeRefused { .. })
    ));
}

#[test]
fn linked_worktree_operation_is_refused_then_its_index_follows_rewritten_head() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("primary");
    fs::create_dir(&path).unwrap();
    git(&path, &["init", "-q"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(&path, &["add", "--all"]);
    git(&path, &["commit", "-qm", "root"]);
    let linked = directory.path().join("linked");
    git(&path, &["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap()]);
    let second = directory.path().join("second");
    git(&path, &["worktree", "add", "-q", "-b", "second", second.to_str().unwrap()]);
    let linked_git_dir =
        std::path::PathBuf::from(git(&linked, &["rev-parse", "--absolute-git-dir"]));
    fs::create_dir(linked_git_dir.join("rebase-merge")).unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    assert!(matches!(
        purge_history(&path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::HistoryPurgeRefused { .. })
    ));
    fs::remove_dir(linked_git_dir.join("rebase-merge")).unwrap();
    let report =
        purge_history(&path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.refs_updated.len(), 3);
    assert_eq!(git(&linked, &["ls-files"]), "safe");
    assert!(linked.join(".env").exists());
    assert_eq!(git(&linked, &["status", "--porcelain", "--untracked-files=no"]), "");
    assert_eq!(git(&second, &["ls-files"]), "safe");
    assert!(second.join(".env").exists());
    assert_eq!(git(&second, &["status", "--porcelain", "--untracked-files=no"]), "");
}

#[test]
fn annotated_and_lightweight_tags_follow_the_rewritten_commit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "base"]);
    fs::write(path.join("safe"), b"changed").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "tagged"]);
    git(path, &["tag", "light"]);
    git(path, &["tag", "-a", "annotated", "-m", "release"]);
    let repository = git2::Repository::open(path).unwrap();
    let odb = repository.odb().unwrap();
    let tag_ref = repository.find_reference("refs/tags/annotated").unwrap();
    let mut tag_bytes = odb.read(tag_ref.target().unwrap()).unwrap().data().to_vec();
    tag_bytes
        .extend_from_slice(b"\n-----BEGIN PGP SIGNATURE-----\nfake\n-----END PGP SIGNATURE-----\n");
    let signed_oid = odb.write(git2::ObjectType::Tag, &tag_bytes).unwrap();
    repository
        .find_reference("refs/tags/annotated")
        .unwrap()
        .set_target(signed_oid, "signed fixture")
        .unwrap();
    let old_tag = git(path, &["rev-parse", "refs/tags/annotated"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.refs_updated.len(), 3);
    assert_eq!(report.signatures_dropped, 1);
    assert_eq!(git(path, &["rev-parse", "refs/tags/light"]), git(path, &["rev-parse", "HEAD"]));
    assert_eq!(
        git(path, &["rev-parse", "refs/tags/annotated^{}"]),
        git(path, &["rev-parse", "HEAD"])
    );
    assert_ne!(git(path, &["rev-parse", "refs/tags/annotated"]), old_tag);
    assert_eq!(
        git(path, &["for-each-ref", "--format=%(contents)", "refs/tags/annotated"]),
        "release"
    );
    assert!(!git(path, &["cat-file", "tag", "annotated"]).contains("BEGIN PGP SIGNATURE"));
}

#[test]
fn notes_follow_rewritten_commit_ids() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let old = git(path, &["rev-parse", "HEAD"]);
    git(path, &["notes", "add", "-m", "review note", "HEAD"]);
    git(path, &["notes", "append", "-m", "followup", "HEAD"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(report.refs_updated.iter().any(|change| change.ref_name == "refs/notes/commits"));
    assert_ne!(git(path, &["rev-parse", "HEAD"]), old);
    assert!(git(path, &["notes", "show", "HEAD"]).contains("review note"));
    assert!(git(path, &["notes", "show", "HEAD"]).contains("followup"));
    let new = git(path, &["rev-parse", "HEAD"]);
    let historical_note_keys = git(path, &["ls-tree", "-r", "--name-only", "refs/notes/commits^"]);
    let historical_note_keys = historical_note_keys.replace('/', "");
    assert!(historical_note_keys.contains(&new));
    assert!(!historical_note_keys.contains(&old));
}

#[test]
fn side_branch_secret_is_dropped_without_flattening_the_merge() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"base").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "base"]);
    let trunk = git(path, &["symbolic-ref", "--short", "HEAD"]);
    git(path, &["checkout", "-qb", "side"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "side secret"]);
    git(path, &["checkout", "-q", &trunk]);
    fs::write(path.join("safe"), b"trunk").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "trunk"]);
    git(path, &["merge", "--no-ff", "-qm", "merge", "side"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(report.commits_dropped >= 1);
    let parents = git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    let parts: Vec<_> = parents.split_whitespace().collect();
    assert_eq!(parts.len(), 3);
    assert_ne!(parts[1], parts[2]);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "safe");
}

#[test]
fn glob_removes_original_and_renamed_secret_paths() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    fs::create_dir(path.join("config")).unwrap();
    git(path, &["mv", ".env", "config/.env"]);
    git(path, &["commit", "-qm", "rename"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Glob { pattern: b"**/.env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(report.commits_dropped >= 1);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "safe");
}

#[test]
fn stash_untracked_parent_is_rewritten() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "base"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["stash", "push", "-u", "-m", "secret stash"]);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "refs/stash^3"]), ".env");
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Keep,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(report.refs_updated.iter().any(|change| change.ref_name == "refs/stash"));
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "refs/stash^3"]), "");
}

#[test]
fn hundred_thousand_commits_visit_shared_tree_and_blob_once() {
    use std::cell::Cell;

    const HISTORY_COMMITS: usize = 100_000;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let repository = git2::Repository::open(path).unwrap();
    let head = repository.head().unwrap();
    let branch = head.name().unwrap().to_owned();
    let mut parent = head.target().unwrap();
    let tree = repository.find_commit(parent).unwrap().tree_id();
    let odb = repository.odb().unwrap();
    for index in 0..HISTORY_COMMITS {
        let bytes = format!(
            "tree {tree}\nparent {parent}\nauthor Fixture <fixture@example.test> 1 +0000\ncommitter Fixture <fixture@example.test> 1 +0000\n\nsame tree {index}\n"
        );
        parent = odb.write(git2::ObjectType::Commit, bytes.as_bytes()).unwrap();
    }
    repository.find_reference(&branch).unwrap().set_target(parent, "fixture tip").unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let trees = Cell::new(0);
    let blobs = Cell::new(0);
    let report = purge_history_with_visit_observer(
        path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|kind, _| match kind {
            git2::ObjectType::Tree => trees.set(trees.get() + 1),
            git2::ObjectType::Blob => blobs.set(blobs.get() + 1),
            _ => {}
        },
    )
    .unwrap();
    assert_eq!(report.commits_scanned, HISTORY_COMMITS + 1);
    assert_eq!(trees.get(), 1);
    assert_eq!(blobs.get(), 1);
}

#[test]
fn signed_commit_header_is_removed_and_counted() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let repository = git2::Repository::open(path).unwrap();
    let mut branch = repository.head().unwrap();
    let oid = branch.target().unwrap();
    let odb = repository.odb().unwrap();
    let raw = odb.read(oid).unwrap();
    let split = raw.data().windows(2).position(|window| window == b"\n\n").unwrap();
    let mut signed = raw.data()[..split].to_vec();
    signed.extend_from_slice(b"\ngpgsig fake-signature\n continuation");
    signed.extend_from_slice(&raw.data()[split..]);
    let signed_oid = odb.write(git2::ObjectType::Commit, &signed).unwrap();
    branch.set_target(signed_oid, "signed fixture").unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.signatures_dropped, 1);
    assert!(!git(path, &["cat-file", "commit", "HEAD"]).contains("gpgsig"));
}

#[test]
fn remote_ref_report_includes_literal_redaction_only_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("kept"), b"token=abc123").unwrap();
    git(path, &["add", "kept"]);
    git(path, &["commit", "-qm", "secret"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let remote_oid = git(path, &["rev-parse", "refs/remotes/origin/main"]);
    let request = PurgeRequest {
        paths: Vec::new(),
        refs: RefScope::All,
        replace_text: vec![SecretPattern::Literal { bytes: b"abc123".to_vec() }],
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.remotes_containing.len(), 1);
    let remote = &report.remotes_containing[0];
    assert_eq!(remote.remote, "origin");
    assert_eq!(remote.branch, "main");
    assert_eq!(remote.old_remote_oid, remote_oid);
    assert_eq!(git(path, &["show", "refs/remotes/origin/main:kept"]), "token=abc123");
    assert_eq!(git(path, &["show", "HEAD:kept"]), "token=***REMOVED***");
}

#[test]
fn remote_ref_report_excludes_symbolic_remote_head_from_push_targets() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("secret"), b"secret").unwrap();
    fs::write(path.join("kept"), b"kept").unwrap();
    git(path, &["add", "secret", "kept"]);
    git(path, &["commit", "-qm", "secret"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(path, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
    let repository = Repository::open(path).unwrap();
    let population = repository
        .references_glob("refs/remotes/*")
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .len();
    assert_eq!(population, 2);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"secret".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.remotes_containing.len(), 1);
    let remote = &report.remotes_containing[0];
    assert_eq!(remote.ref_name, "refs/remotes/origin/main");
    assert_eq!(remote.remote, "origin");
    assert_eq!(remote.branch, "main");
    assert_eq!(remote.old_remote_oid, git(path, &["rev-parse", "refs/remotes/origin/main"]));
}

#[test]
fn remote_ref_report_rejects_malformed_remote_name() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("secret"), b"secret").unwrap();
    fs::write(path.join("kept"), b"kept").unwrap();
    git(path, &["add", "secret", "kept"]);
    git(path, &["commit", "-qm", "secret"]);
    git(path, &["update-ref", "refs/remotes/bad", "HEAD"]);
    let repository = Repository::open(path).unwrap();
    let population = repository
        .references_glob("refs/remotes/*")
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .len();
    assert_eq!(population, 1);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"secret".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let error = purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .unwrap_err();
    assert!(
        matches!(error, Error::HistoryPurgeMalformedRemoteRef { ref_name } if ref_name == "refs/remotes/bad")
    );
}

#[test]
fn detached_linked_head_moves_with_the_transaction_and_undo_restores_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("primary");
    fs::create_dir(&path).unwrap();
    git(&path, &["init", "-q"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(&path, &["add", "--all"]);
    git(&path, &["commit", "-qm", "root"]);
    let linked = directory.path().join("detached");
    git(&path, &["worktree", "add", "--detach", "-q", linked.to_str().unwrap(), "HEAD"]);
    let old = git(&linked, &["rev-parse", "HEAD"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(&path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(
        report.refs_updated.iter().any(|change| change.ref_name.starts_with("worktrees/")
            && change.ref_name.ends_with("/HEAD"))
    );
    assert_ne!(git(&linked, &["rev-parse", "HEAD"]), old);
    assert_eq!(git(&linked, &["ls-files"]), "safe");
    assert!(linked.join(".env").exists());
    undo_history_purge(&path, &report.purge_id, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), old);
}

fn secret_repository(path: &Path) {
    fs::create_dir(path).unwrap();
    git(path, &["init", "-q", "-b", "main"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
}

fn secret_request(refs: RefScope) -> PurgeRequest {
    PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    }
}

#[test]
fn purge_and_undo_from_a_linked_worktree_move_every_detached_head() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("primary");
    secret_repository(&path);
    let linked = directory.path().join("linked");
    let other = directory.path().join("other");
    for worktree in [&linked, &other] {
        git(&path, &["worktree", "add", "--detach", "-q", worktree.to_str().unwrap(), "HEAD"]);
    }
    git(&path, &["checkout", "-q", "--detach"]);
    let old = git(&path, &["rev-parse", "HEAD"]);
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;

    let report = purge_history(&linked, &secret_request(RefScope::All), environment).unwrap();

    let new = git(&path, &["rev-parse", "refs/heads/main"]);
    assert_ne!(new, old);
    for worktree in [&path, &linked, &other] {
        assert_eq!(git(worktree, &["rev-parse", "HEAD"]), new);
    }
    undo_history_purge(&linked, &report.purge_id, environment).unwrap();
    for worktree in [&path, &linked, &other] {
        assert_eq!(git(worktree, &["rev-parse", "HEAD"]), old);
    }
}

#[test]
fn a_purge_that_stops_between_two_refs_can_be_undone() {
    let names = ["refs/heads/first", "refs/heads/second"];
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let mut interrupted = 0;
    for blocked in names {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("primary");
        secret_repository(&path);
        let old = git(&path, &["rev-parse", "HEAD"]);
        for name in names {
            git(&path, &["update-ref", name, &old]);
        }
        let reflog = path.join(".git/logs").join(blocked);
        fs::remove_file(&reflog).unwrap();
        fs::create_dir(&reflog).unwrap();
        fs::write(reflog.join("child"), b"").unwrap();
        let refs = RefScope::Explicit { refs: names.map(str::to_owned).to_vec() };

        purge_history(&path, &secret_request(refs), environment).unwrap_err();

        let rewritten = names.iter().any(|name| git(&path, &["rev-parse", name]) != old);
        let pending = list_history_purges(&path).unwrap();
        assert_eq!(pending.len(), usize::from(rewritten));
        fs::remove_dir_all(&reflog).unwrap();
        for manifest in &pending {
            undo_history_purge(&path, &manifest.purge_id, environment).unwrap();
            interrupted += 1;
        }
        for name in names {
            assert_eq!(git(&path, &["rev-parse", name]), old);
        }
        assert!(git(&path, &["for-each-ref", "refs/gitvane"]).is_empty());
    }
    assert_eq!(interrupted, 1);
}

#[test]
fn bracket_pathspec_matches_classes_and_negated_classes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("secret-a.pem"), b"a").unwrap();
    fs::write(path.join("secret-b.pem"), b"b").unwrap();
    fs::write(path.join("secret-c.pem"), b"c").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let request = PurgeRequest {
        paths: vec![
            PathMatcher::Glob { pattern: b"secret-[ab].pem".to_vec() },
            PathMatcher::Glob { pattern: b"secret-[!ab].pem".to_vec() },
        ],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.blobs_removed, 3);
    assert_eq!(git(path, &["ls-tree", "-r", "--name-only", "HEAD"]), "safe");
}

#[test]
fn explicit_ref_does_not_rewrite_an_unrelated_detached_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("primary");
    fs::create_dir(&path).unwrap();
    git(&path, &["init", "-q"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    git(&path, &["add", "safe"]);
    git(&path, &["commit", "-qm", "base"]);
    let base = git(&path, &["rev-parse", "HEAD"]);
    let linked = directory.path().join("detached");
    git(&path, &["worktree", "add", "--detach", "-q", linked.to_str().unwrap(), &base]);
    fs::write(path.join(".env"), b"selected secret").unwrap();
    git(&path, &["add", ".env"]);
    git(&path, &["commit", "-qm", "selected"]);
    fs::write(linked.join(".env"), b"unrelated secret").unwrap();
    git(&linked, &["add", ".env"]);
    git(&linked, &["commit", "-qm", "detached"]);
    let detached = git(&linked, &["rev-parse", "HEAD"]);
    let selected = git(&path, &["symbolic-ref", "HEAD"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::Explicit { refs: vec![selected.clone()] },
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(&path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(report.refs_updated.len(), 1);
    assert_eq!(report.refs_updated[0].ref_name, selected);
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), detached);
    assert_eq!(git(&linked, &["show", "HEAD:.env"]), "unrelated secret");
}

#[test]
fn finalize_allows_two_pending_purges_with_shared_old_history() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let main = git(path, &["symbolic-ref", "HEAD"]);
    git(path, &["branch", "phase4"]);
    let old_blob = git(path, &["rev-parse", "HEAD:.env"]);
    let mut request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::Explicit { refs: vec![main] },
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let first =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    request.refs = RefScope::Explicit { refs: vec!["refs/heads/phase4".to_owned()] };
    let second =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_ne!(first.purge_id, second.purge_id);
    assert_eq!(first.refs_updated.len(), 1);
    assert_eq!(second.refs_updated.len(), 1);

    finalize_history_purge(path, &first.purge_id, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(
        git(path, &["rev-parse", &second.refs_updated[0].backup_ref]),
        second.refs_updated[0].old_oid
    );
    assert_eq!(git(path, &["cat-file", "-t", &old_blob]), "blob");
    finalize_history_purge(
        path,
        &second.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!path.join(".git/gitvane/purges").join(format!("{}.json", first.purge_id)).exists());
    assert!(!path.join(".git/gitvane/purges").join(format!("{}.json", second.purge_id)).exists());
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["cat-file", "-e", &old_blob])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn finalize_accepts_a_clean_advanced_ref() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let rewritten = report.refs_updated[0].new_oid.clone();
    fs::write(path.join("later"), b"later").unwrap();
    git(path, &["add", "later"]);
    git(path, &["commit", "-qm", "later"]);
    let advanced = git(path, &["rev-parse", "HEAD"]);
    assert_ne!(advanced, rewritten);

    finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(git(path, &["rev-parse", "HEAD"]), advanced);
}

#[test]
fn finalize_refuses_a_moved_ref_that_reaches_purged_content() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let change = &report.refs_updated[0];
    git(path, &["update-ref", &change.ref_name, &change.old_oid, &change.new_oid]);

    let error = finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::HistoryPurgeRefused { reason } if reason.contains(&change.ref_name))
    );
    assert_eq!(git(path, &["rev-parse", &change.backup_ref]), change.old_oid);
}

#[test]
fn finalize_scans_unrecorded_purge_namespace_refs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "root"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let unrecorded = format!("refs/gitvane/purge/{}/refs/heads/rogue", report.purge_id);
    git(path, &["update-ref", &unrecorded, &report.refs_updated[0].old_oid]);

    let error = finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::HistoryPurgeRefused { reason } if reason.contains(&unrecorded)));
}

#[test]
fn finalize_preserves_earlier_unaffected_stash_entries() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"base").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "base"]);
    fs::write(path.join("safe"), b"older stash").unwrap();
    git(path, &["stash", "push", "-m", "older"]);
    let older = git(path, &["rev-parse", "refs/stash"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["stash", "push", "-u", "-m", "purged"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Keep,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let entries = git(path, &["stash", "list", "--format=%H"]);
    assert!(entries.lines().any(|entry| entry == older));
    assert_eq!(git(path, &["show", "stash@{1}:safe"]), "older stash");
}

#[test]
fn finalize_removes_every_repeated_rewritten_stash_entry() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"base").unwrap();
    git(path, &["add", "safe"]);
    git(path, &["commit", "-qm", "base"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["stash", "push", "-u", "-m", "purged"]);
    let old_stash = git(path, &["rev-parse", "refs/stash"]);
    let old_blob = git(path, &["rev-parse", "refs/stash^3:.env"]);
    let repo = git2::Repository::open(path).unwrap();
    let mut reflog = repo.reflog("refs/stash").unwrap();
    let oid = git2::Oid::from_str(&old_stash).unwrap();
    let signature = repo.signature().unwrap();
    reflog.append(oid, &signature, Some("repeated stash")).unwrap();
    reflog.append(oid, &signature, Some("repeated stash")).unwrap();
    reflog.write().unwrap();
    assert_eq!(
        git(path, &["stash", "list", "--format=%H"])
            .lines()
            .filter(|entry| *entry == old_stash)
            .count(),
        3
    );
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Keep,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!git(path, &["stash", "list", "--format=%H"]).lines().any(|entry| entry == old_stash));
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["cat-file", "-e", &old_blob])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn finalize_refuses_when_an_excluded_remote_ref_keeps_the_purged_blob() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("safe"), b"safe").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "base"]);
    let blob = git(path, &["rev-parse", "HEAD:.env"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let error = finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::HistoryPurgeRefused { reason } if reason.contains("refs/remotes/origin/main"))
    );
    assert_eq!(
        git(path, &["rev-parse", &report.refs_updated[0].backup_ref]),
        report.refs_updated[0].old_oid
    );
    assert_eq!(git(path, &["cat-file", "-t", &blob]), "blob");
}

#[test]
fn finalize_expires_an_excluded_remote_refs_old_reflog_entry() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "secret"]);
    let old_commit = git(path, &["rev-parse", "HEAD"]);
    let old_blob = git(path, &["rev-parse", "HEAD:.env"]);
    git(path, &["update-ref", "refs/remotes/origin/main", &old_commit]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    let new_commit = git(path, &["rev-parse", "HEAD"]);
    git(path, &["update-ref", "refs/remotes/origin/main", &new_commit, &old_commit]);
    assert!(
        git(path, &["reflog", "show", "--format=%H", "refs/remotes/origin/main"])
            .lines()
            .any(|entry| entry == old_commit)
    );
    finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["cat-file", "-e", &old_blob])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn finalize_refuses_a_tag_that_points_to_a_purged_blob() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "secret"]);
    let blob = git(path, &["rev-parse", "HEAD:.env"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let report =
        purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    git(path, &["tag", "-a", "old-blob", "-m", "old blob", &blob]);
    let error = finalize_history_purge(
        path,
        &report.purge_id,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::HistoryPurgeRefused { reason } if reason.contains("refs/tags/old-blob"))
    );
    assert_eq!(git(path, &["cat-file", "-t", &blob]), "blob");
}

#[test]
fn finalize_marker_read_is_bounded_to_the_id_and_one_extra_byte() {
    let source = include_str!("../src/history_purge.rs");
    let finalize = source
        .split_once("pub fn finalize_history_purge(")
        .expect("finalize implementation")
        .1
        .split_once("pub fn list_history_purges(")
        .expect("next public function")
        .0;

    assert!(finalize.contains("file.take((id.len() + ONE) as u64)"));
    assert!(!finalize.contains("fs::read(&marker)"));
}

#[test]
fn appended_ignore_rule_preserves_a_trailing_space_in_the_filename() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("secret "), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "secret"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"secret ".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: true,
        expected_plan_fingerprint: None,
    };
    purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(fs::read(path.join(".gitignore")).unwrap(), b"/secret\\ \n");
    let ignored = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["check-ignore", "-q", "secret "])
        .status()
        .unwrap();
    assert!(ignored.success());
}

#[test]
fn appended_ignore_rule_preserves_two_trailing_spaces_in_the_filename() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join("secret  "), b"secret").unwrap();
    fs::write(path.join("safe"), b"safe").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "secret"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b"secret  ".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: true,
        expected_plan_fingerprint: None,
    };
    purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(fs::read(path.join(".gitignore")).unwrap(), b"/secret\\ \\ \n");
    let ignored = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["check-ignore", "-q", "secret  "])
        .status()
        .unwrap();
    assert!(ignored.success());
}

#[test]
fn appended_ignore_rule_starts_on_a_new_line() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".gitignore"), b"other").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "base"]);
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: true,
        expected_plan_fingerprint: None,
    };
    purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(fs::read(path.join(".gitignore")).unwrap(), b"other\n/.env\n");
    let ignored = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["check-ignore", "-q", ".env"])
        .status()
        .unwrap();
    assert!(ignored.success());
}

#[test]
fn purge_gitignore_append_keeps_writes_to_existing_inode() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".gitignore"), b"existing\n").unwrap();
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", "--all"]);
    git(path, &["commit", "-qm", "base"]);
    let mut collaborator =
        fs::OpenOptions::new().append(true).open(path.join(".gitignore")).unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: true,
        expected_plan_fingerprint: None,
    };

    purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited).unwrap();
    collaborator.write_all(b"collaborator-rule\n").unwrap();
    collaborator.sync_all().unwrap();

    assert_eq!(fs::read(path.join(".gitignore")).unwrap(), b"existing\n/.env\ncollaborator-rule\n");
}

#[test]
fn purge_refuses_gitignore_symlink_before_changing_refs() {
    let directory = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-q"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    fs::write(path.join(".env"), b"secret").unwrap();
    git(path, &["add", ".env"]);
    git(path, &["commit", "-qm", "secret"]);
    let head = git(path, &["rev-parse", "HEAD"]);
    let target = external.path().join("ignore-target");
    fs::write(&target, b"external\n").unwrap();
    symlink(&target, path.join(".gitignore")).unwrap();
    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: b".env".to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: false,
        add_to_gitignore: true,
        expected_plan_fingerprint: None,
    };

    let result = purge_history(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited);

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(fs::read(target).unwrap(), b"external\n");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
}
