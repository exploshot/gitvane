use shared_errors::Error;
use shared_types::{
    DiffContextRequest, DiffFileStats, DiffTarget, GraphPageRequest, GraphRefsPageRequest,
    WorkingFileRead,
};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::{GitScheduler, SchedulerLimits};
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read, execute_read,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const CALLER_PULL_CASE: &str = "GITVANE_CALLER_PULL_CASE";
const SNAPSHOT_FILE: &str = "large.bin";
const CANCEL_SNAPSHOT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const CANCEL_CHECKPOINT_CALL: usize = 8;
const CANCELLED_SNAPSHOT: &str = "snapshot checkpoint cancelled";
const HEAD_FILE: &str = "HEAD";
const RETAINED_LOG_PAGE_LIMIT: u32 = 1;
const RETAINED_LOG_HISTORY_FLOOR: usize = 2;

#[tokio::test]
async fn retained_plain_log_cursor_round_trips_through_admitted_reads() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let first = repo.commit(Some("HEAD"), &signature, &signature, "first", &tree, &[]).unwrap();
    let parent = repo.find_commit(first).unwrap();
    let second =
        repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    let mut walk = repo.revwalk().unwrap();
    walk.push_head().unwrap();
    let population = walk.count();
    assert!(population >= RETAINED_LOG_HISTORY_FLOOR);

    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let pages = git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default()).unwrap();
    assert!(!pages.is_portable());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: None,
        graph_pages: Some(Arc::new(Mutex::new(pages))),
        history_index: None,
        review_store: None,
    };
    let first_page = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::LogPage {
            request: GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: None,
                limit: RETAINED_LOG_PAGE_LIMIT,
            },
            positive_refs: vec![second.to_string()],
            filter: git_engine::LogFilter::default(),
            graph: false,
            oneline: true,
            cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap();
    let ReadResult::LogPage { page, .. } = first_page else { panic!("expected plain log page") };
    assert_eq!(page.nodes.len(), RETAINED_LOG_PAGE_LIMIT as usize);
    assert_eq!(page.nodes[0].sha, second.to_string());
    let cursor = page.next_cursor.expect("retained cursor");

    let next_page = execute_read(
        scope,
        &scheduler,
        services,
        path,
        ReadOperation::LogPage {
            request: GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: Some(cursor),
                limit: RETAINED_LOG_PAGE_LIMIT,
            },
            positive_refs: Vec::new(),
            filter: git_engine::LogFilter::default(),
            graph: false,
            oneline: true,
            cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap();
    let ReadResult::LogPage { page, .. } = next_page else { panic!("expected resumed log page") };
    assert_eq!(page.nodes.len(), RETAINED_LOG_PAGE_LIMIT as usize);
    assert_eq!(page.nodes[0].sha, first.to_string());
    assert!(page.next_cursor.is_none());
}

#[tokio::test]
async fn graph_refs_page_dispatches_through_runtime_for_a_captured_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let head = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "fixture", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let services = ReadServices {
        graph_pages: Some(Arc::new(Mutex::new(
            git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default()).unwrap(),
        ))),
        ..ReadServices::default()
    };
    let page = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::GraphPage {
            request: GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: None,
                limit: 1,
            },
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_graph_page()
    .unwrap();
    assert_eq!(page.nodes.len(), 1);
    let operation = ReadOperation::GraphRefsPage {
        request: GraphRefsPageRequest { snapshot_id: page.snapshot_id.clone(), offset: 0 },
    };
    assert_eq!(operation.command_name(), "get_commit_graph_refs_page");
    let result = execute_read(
        scope,
        &scheduler,
        services,
        path,
        operation,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_graph_refs_page()
    .unwrap();
    assert_eq!(result.snapshot_id, page.snapshot_id);
    assert_eq!(result.total_refs, 1);
    assert_eq!(result.refs.len(), 1);
    assert_eq!(result.refs[0].target_sha, head.to_string());
    assert!(result.refs[0].is_head);
    assert!(result.next_offset.is_none());
}

#[tokio::test]
async fn graph_cache_read_refuses_a_repository_that_no_longer_opens() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let database = Arc::new(store::open_in_memory().unwrap());
    let cache = Arc::new(GraphCacheService::new(database).unwrap());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: Some(cache.clone()),
        graph_pages: None,
        history_index: None,
        review_store: None,
    };
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let initial = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::CommitGraph { seed_filter: None },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("graph cache can read the repository");
    assert!(matches!(initial, ReadResult::CommitGraph(_)));
    std::fs::remove_file(path.join(".git").join(HEAD_FILE)).unwrap();

    let unavailable = execute_read(
        scope,
        &scheduler,
        services,
        path,
        ReadOperation::CommitGraph { seed_filter: None },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(matches!(unavailable, Err(Error::RepositoryPathUnavailable { .. })));
    cache.shutdown().unwrap();
}

#[tokio::test]
async fn status_snapshot_bounds_paths_and_hash_bytes_and_checkpoints_during_hashing() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    git2::Repository::init(&path).unwrap();
    let file = std::fs::File::create(path.join(SNAPSHOT_FILE)).unwrap();
    let repo_path = path.to_str().unwrap();
    let too_many = vec![SNAPSHOT_FILE.to_owned(); git_engine::MAX_STATUS_SNAPSHOT_PATHS + 1];
    assert!(matches!(
        git_engine::get_status_snapshot(repo_path, &too_many),
        Err(Error::Validation { .. })
    ));
    file.set_len(git_engine::MAX_STATUS_SNAPSHOT_HASH_BYTES + 1).unwrap();
    assert!(matches!(
        git_engine::get_status_snapshot(repo_path, &[SNAPSHOT_FILE.to_owned()]),
        Err(Error::Validation { .. })
    ));

    file.set_len(CANCEL_SNAPSHOT_FILE_BYTES).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let admission = Arc::new(scope.admit(&path).unwrap());
    let checkpoints = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&checkpoints);
    let result = execute_admitted_read(
        ReadAuthority::new(scope, admission, HistoryOwner::in_process()),
        &GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        ReadOperation::StatusSnapshot { paths: vec![SNAPSHOT_FILE.to_owned()] },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        move || {
            if observed.fetch_add(1, Ordering::SeqCst) + 1 == CANCEL_CHECKPOINT_CALL {
                return Err(Error::Validation { reason: CANCELLED_SNAPSHOT.to_owned() });
            }
            Ok(())
        },
    )
    .await;
    assert!(matches!(result, Err(Error::Validation { reason }) if reason == CANCELLED_SNAPSHOT));
    assert_eq!(checkpoints.load(Ordering::SeqCst), CANCEL_CHECKPOINT_CALL);
}

#[tokio::test]
async fn configured_pull_policy_honours_caller_config() {
    if std::env::var_os(CALLER_PULL_CASE).is_none() {
        for (case, key, value) in [("rebase", "pull.rebase", "false"), ("ff", "pull.ff", "only")] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "reads::configured_pull_policy_honours_caller_config",
                    "--nocapture",
                ])
                .env(CALLER_PULL_CASE, case)
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", key)
                .env("GIT_CONFIG_VALUE_0", value)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    repo.commit(Some("refs/heads/main"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    repo.config().unwrap().set_bool("pull.rebase", true).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let result = execute_read(
        scope,
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::ConfiguredPullPolicy {},
        None,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .await
    .unwrap();
    let expected = match std::env::var(CALLER_PULL_CASE).unwrap().as_str() {
        "rebase" => shared_types::PullPolicy::Merge,
        "ff" => shared_types::PullPolicy::FastForwardOnly,
        case => panic!("unexpected case: {case}"),
    };
    assert!(matches!(result, ReadResult::ConfiguredPullPolicy(Some(policy)) if policy == expected));
    let key = std::env::var("GIT_CONFIG_KEY_0").unwrap();
    let stock = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["config", "--get", &key])
        .output()
        .unwrap();
    assert!(stock.status.success());
    assert_eq!(
        String::from_utf8(stock.stdout).unwrap().trim_end(),
        std::env::var("GIT_CONFIG_VALUE_0").unwrap()
    );
}

#[tokio::test]
async fn every_registered_read_runs_headlessly_against_a_granted_repository() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    let text = (1..=80).map(|n| format!("line {n}\n")).collect::<String>();
    std::fs::write(path.join("sample.txt"), &text).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("sample.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    assert!(!index.is_empty());
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("refs/heads/main"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    repo.remote("origin", path.to_str().unwrap()).unwrap();
    repo.config().unwrap().set_bool("pull.rebase", true).unwrap();
    std::fs::write(path.join("sample.txt"), text.replace("line 40\n", "changed line 40\n"))
        .unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let database = Arc::new(store::open_or_create(&root.path().join("cache.redb")).unwrap());
    let cache = Arc::new(GraphCacheService::new(database).unwrap());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: Some(cache.clone()),
        graph_pages: Some(Arc::new(Mutex::new(
            git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default()).unwrap(),
        ))),
        history_index: None,
        review_store: None,
    };
    let target = DiffTarget::WorkdirToIndex;
    let file = execute_read(
        scope.clone(),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::DiffFile { target: target.clone(), path: "sample.txt".into() },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_diff_file()
    .unwrap();
    let context = file.context.unwrap();
    let commit_sha = repo.head().unwrap().target().unwrap().to_string();
    let operations = vec![
        ReadOperation::CommitGraph { seed_filter: None },
        ReadOperation::Branches {},
        ReadOperation::PrepareBranchCleanup {
            base_ref: "HEAD".into(),
            stale_after_days: workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
            include_ignored: false,
            fresh_grace: std::time::Duration::ZERO,
            leased_paths: Default::default(),
            dry_run: true,
        },
        ReadOperation::BranchHygiene {
            base_ref: "HEAD".into(),
            stale_after_days: workspace_runtime::branch_hygiene::DEFAULT_STALE_AFTER_DAYS,
        },
        ReadOperation::Tags {},
        ReadOperation::ResolveRevision { revision: "HEAD".into() },
        ReadOperation::ResolveHeadCommit {},
        ReadOperation::ResolveMergeBase {
            base_sha: commit_sha.clone(),
            head_sha: commit_sha.clone(),
        },
        ReadOperation::IsAncestor {
            ancestor_sha: commit_sha.clone(),
            descendant_sha: commit_sha.clone(),
        },
        ReadOperation::ContextTarget {
            commit_oid: commit_sha.clone(),
            branch_name: Some("main".into()),
        },
        ReadOperation::Status {},
        ReadOperation::WorktreeStates { paths: vec![path.to_str().unwrap().to_owned()] },
        ReadOperation::ChangeToken {},
        ReadOperation::Diff { target: target.clone() },
        ReadOperation::DiffFiles { target: target.clone(), tracked_only: false },
        ReadOperation::DiffStats {
            target: target.clone(),
            paths: vec!["sample.txt".into()],
            tracked_only: false,
        },
        ReadOperation::DiffFile { target: target.clone(), path: "sample.txt".into() },
        ReadOperation::DiffPath { target, path: "absent.txt".into(), ignore_whitespace: false },
        ReadOperation::DiffContext {
            request: DiffContextRequest { context, old_start: 1, new_start: 1, count: 3 },
        },
        ReadOperation::WorkingFile { path: "sample.txt".into() },
        ReadOperation::ConfiguredFetchRefspecs { remote_name: "origin".into() },
        ReadOperation::ConfiguredPullPolicy {},
        ReadOperation::StashShowConfig {},
        ReadOperation::StashShowPatch {
            old_sha: None,
            new_sha: commit_sha.clone(),
            untracked_sha: None,
        },
        ReadOperation::GraphPage {
            request: GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: None,
                limit: 20,
            },
        },
    ];
    let operation_count = operations.len();
    assert!(operation_count > 0);
    let mut seen = BTreeSet::new();
    for operation in operations {
        assert!(seen.insert(operation.command_name()));
        let decoded: ReadOperation =
            serde_json::from_value(serde_json::to_value(&operation).unwrap()).unwrap();
        let result = execute_read(
            scope.clone(),
            &scheduler,
            services.clone(),
            path.clone(),
            decoded,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap();
        assert!(result.matches(&operation));
        match result {
            ReadResult::IssuePrefixSources(_)
            | ReadResult::MessageInsights(_)
            | ReadResult::MessageInsightsSample(_)
            | ReadResult::Remotes(_)
            | ReadResult::ResolveRepositoryProviderLink(_)
            | ReadResult::BuildRebase(_)
            | ReadResult::RebaseAvailability(_)
            | ReadResult::HistoryReorderPreflight(_)
            | ReadResult::ParseRebase(_)
            | ReadResult::MergeRecovery(_)
            | ReadResult::MergeConflicts(_)
            | ReadResult::StructuralMergePaths(_)
            | ReadResult::RebaseRecoveries(_)
            | ReadResult::InProgressOperations(_)
            | ReadResult::PreviewBranchIntegration(_)
            | ReadResult::PreviewBranchIntegrationUndo(_)
            | ReadResult::BranchIntegrationSessions(_)
            | ReadResult::BranchIntegrationMovedCommits(_)
            | ReadResult::BranchIntegrationConflicts(_)
            | ReadResult::Worktrees(_)
            | ReadResult::BranchRemoteContainment(_)
            | ReadResult::WorktreeState(_)
            | ReadResult::Submodules(_)
            | ReadResult::SubmoduleInspection(_)
            | ReadResult::Subtrees(_)
            | ReadResult::CommitIdentity(_)
            | ReadResult::DestructivePreview(_)
            | ReadResult::CommitIndexStatus(_)
            | ReadResult::CommitIndexProgress(_)
            | ReadResult::FirstWindowPreview(_)
            | ReadResult::CommitRange(_)
            | ReadResult::CommitPosition(_)
            | ReadResult::RevealCommit(_)
            | ReadResult::RepositoryActivity(_)
            | ReadResult::Stashes(_)
            | ReadResult::HistoryPurges(_)
            | ReadResult::HistorySize(_)
            | ReadResult::DependencyInventory(_)
            | ReadResult::DependencyOrigin(_)
            | ReadResult::DependencyTree(_)
            | ReadResult::DependencyPaths(_)
            | ReadResult::DependencyLocations(_)
            | ReadResult::DependencyUsages(_)
            | ReadResult::DependencyBumpPlan(_)
            | ReadResult::StatusSnapshot(_)
            | ReadResult::RemoteShow(_)
            | ReadResult::CommitPatch(_)
            | ReadResult::FileHotspots(_)
            | ReadResult::Coupling(_)
            | ReadResult::OwnershipGaps(_)
            | ReadResult::GraphDateMap(_)
            | ReadResult::GraphDateSelection(_)
            | ReadResult::GraphHeatRange(_)
            | ReadResult::FileHistory(_)
            | ReadResult::FileAtRevision(_)
            | ReadResult::ListFiles(_)
            | ReadResult::ReadObject(_)
            | ReadResult::BundleVerify(_)
            | ReadResult::ListTree(_)
            | ReadResult::GrepTree(_)
            | ReadResult::FileBlame(_)
            | ReadResult::Changelog(_)
            | ReadResult::ImageBlob(_)
            | ReadResult::ReviewFileDiff(_)
            | ReadResult::ReviewFiles(_)
            | ReadResult::HistorySearch(_)
            | ReadResult::LocalReviewSnapshot(_)
            | ReadResult::LocalReviewDiff(_)
            | ReadResult::GraphRefsPage(_)
            | ReadResult::ConfiguredPushTarget(_)
            | ReadResult::PublishPushTarget(_)
            | ReadResult::PushMappedRemote(_)
            | ReadResult::LogPage { .. } => panic!("unexpected operation"),
            ReadResult::ConfiguredFetchRefspecs(refspecs) => {
                assert_eq!(refspecs.len(), 1);
                assert_eq!(refspecs[0], "+refs/heads/*:refs/remotes/origin/*");
            }
            ReadResult::ConfiguredPullPolicy(policy) => {
                assert_eq!(policy, Some(shared_types::PullPolicy::Rebase));
            }
            ReadResult::ContextTarget(state) => {
                assert!(state.rewrite_reachable);
                assert!(!state.interactive_rebase_range);
                assert!(!state.replay_blocked);
                assert!(!state.has_parent);
                assert!(!state.has_older_neighbor);
                assert_eq!(state.branch_merged, Some(true));
                assert_eq!(state.branch_checked_out, Some(true));
            }
            ReadResult::StashShowConfig(config) => {
                assert!(config.stat);
                assert!(!config.patch);
                assert!(!config.include_untracked);
            }
            ReadResult::StashShowPatch(patch) => {
                assert!(!patch.is_empty());
                assert!(patch.contains("index "));
            }
            ReadResult::CommitGraph(nodes) => assert_eq!(nodes.len(), 1),
            ReadResult::Branches(branches) => assert!(!branches.is_empty()),
            ReadResult::BranchHygiene(report) => assert_eq!(report.base_ref, "HEAD"),
            ReadResult::PrepareBranchCleanup(preparation) => {
                assert_eq!(preparation.report.base_ref, "HEAD");
                assert_eq!(preparation.decisions.len(), 1);
                assert!(preparation.measurement_errors.is_empty());
                assert!(preparation.worktree_logical_bytes.is_empty());
            }
            ReadResult::Tags(tags) => assert!(tags.is_empty()),
            ReadResult::ResolveRevision(oid) => {
                assert_eq!(oid, repo.head().unwrap().target().unwrap().to_string())
            }
            ReadResult::ResolveHeadCommit(oid) => {
                assert_eq!(oid, Some(repo.head().unwrap().target().unwrap().to_string()))
            }
            ReadResult::ResolveMergeBase(oid) => assert_eq!(oid, commit_sha),
            ReadResult::IsAncestor(is_ancestor) => assert!(is_ancestor),
            ReadResult::Status(status) => assert_eq!(status.entries.len(), 1),
            ReadResult::WorktreeStates(states) => {
                assert!(!states.is_empty());
                assert_eq!(states.len(), 1);
                assert!(states[0].state.is_some());
                assert!(states[0].error.is_none());
            }
            ReadResult::ChangeToken(token) => assert!(!token.is_empty()),
            ReadResult::Diff(files) => assert_eq!(files.len(), 1),
            ReadResult::DiffFiles(files) => assert_eq!(files.len(), 1),
            ReadResult::DiffStats(files) => assert_eq!(files.len(), 1),
            ReadResult::DiffFile(file) => assert!(!file.hunks.is_empty()),
            ReadResult::DiffPath(files) => assert!(files.is_empty()),
            ReadResult::DiffContext(lines) => {
                assert_eq!(lines.len(), 3);
                assert_eq!(lines[0].content, "line 1\n");
            }
            ReadResult::WorkingFile(WorkingFileRead::Editable { content, .. }) => {
                assert!(content.contains("changed line 40"))
            }
            ReadResult::WorkingFile(other) => panic!("expected editable file: {other:?}"),
            ReadResult::GraphPage(page) => assert_eq!(page.nodes.len(), 1),
        }
    }
    assert_eq!(seen.len(), operation_count);
    let denied = execute_read(
        Arc::new(RepositoryScope::default()),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(matches!(denied, Err(Error::RepositoryNotInSession { .. })));
    let invalid = execute_read(
        scope,
        &scheduler,
        services,
        path,
        ReadOperation::DiffStats {
            target: DiffTarget::WorkdirToIndex,
            paths: vec!["sample.txt".into(), "sample.txt".into()],
            tracked_only: false,
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(matches!(invalid, Err(Error::Validation { .. })));
    cache.shutdown().unwrap();
}

#[tokio::test]
async fn desktop_diff_stats_include_untracked_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join("untracked.txt"), "new\n").unwrap();
    assert_eq!(repo.index().unwrap().len(), 0);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let desktop = ReadOperation::DiffStats {
        target: DiffTarget::WorkdirToIndex,
        paths: Vec::new(),
        tracked_only: false,
    };
    let stats = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        desktop,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_diff_stats()
    .unwrap();
    assert_eq!(stats.len(), 1);
    assert!(matches!(&stats[0], DiffFileStats::Ready { path, .. } if path == "untracked.txt"));
    let cli = ReadOperation::DiffStats {
        target: DiffTarget::WorkdirToIndex,
        paths: Vec::new(),
        tracked_only: true,
    };
    let tracked = execute_read(
        scope,
        &scheduler,
        ReadServices::default(),
        path,
        cli,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_diff_stats()
    .unwrap();
    assert_eq!(tracked.len(), 0);
}

#[tokio::test]
async fn stash_diff_targets_cover_the_untracked_files_of_a_stash() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "Fixture").unwrap();
    config.set_str("user.email", "fixture@example.test").unwrap();
    std::fs::write(path.join("tracked.txt"), "base\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("tracked.txt")).unwrap();
    index.write().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    std::fs::write(path.join("tracked.txt"), "changed\n").unwrap();
    std::fs::write(path.join("untracked.txt"), "new\n").unwrap();
    let request = shared_types::StashSaveRequest {
        message: None,
        include_untracked: true,
        keep_index: false,
    };
    let stash = git_engine::save_stash(path.to_str().unwrap(), &request).unwrap();
    let untracked_oid = stash.untracked_parent_oid.clone().unwrap();
    let targets = workspace_runtime::commit_diff::stash_diff_targets(
        &stash.parent_oid,
        &stash.oid,
        Some(&untracked_oid),
    );
    assert_eq!(targets.len(), 2);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let mut paths = Vec::new();
    for target in targets {
        let files = execute_read(
            scope.clone(),
            &scheduler,
            ReadServices::default(),
            path.clone(),
            ReadOperation::Diff { target },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_diff()
        .unwrap();
        paths.extend(files.into_iter().filter_map(|file| file.new_path));
    }
    assert!(!paths.is_empty());
    assert_eq!(paths, ["tracked.txt", "untracked.txt"]);
}

#[test]
fn wire_operations_reject_unknown_methods_and_parameters_and_mismatched_results() {
    for value in [
        serde_json::json!({"operation":"shell","parameters":{"command":"git status"}}),
        serde_json::json!({"operation":"status","parameters":{"repoPath":"/tmp/other"}}),
        serde_json::json!({"operation":"branches","parameters":{},"grant":"invented"}),
    ] {
        assert!(serde_json::from_value::<ReadOperation>(value).is_err());
    }
    let result = ReadResult::ChangeToken("token".into());
    assert!(!result.matches(&ReadOperation::Status {}));
    assert!(matches!(result.into_status(), Err(Error::Validation { .. })));
}
