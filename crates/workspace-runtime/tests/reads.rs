use shared_errors::Error;
use shared_types::{
    DiffContextRequest, DiffFileStats, DiffTarget, GraphPageRequest, WorkingFileRead,
};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::jobs::{GitScheduler, SchedulerLimits};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
const HEAD_FILE: &str = "HEAD";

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
        code_index: None,
        history_hits: None,
        lore_servers: None,
    };
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let initial = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::CommitGraph { seed_filter: None },
        None,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(matches!(unavailable, Err(Error::RepositoryPathUnavailable { .. })));
    cache.shutdown().unwrap();
}

#[tokio::test]
async fn bisect_states_are_visible_after_a_new_runtime_start() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let good = repo.commit(Some("HEAD"), &signature, &signature, "root", &tree, &[]).unwrap();
    std::fs::write(path.join("f.txt"), "1").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("f.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.find_commit(good).unwrap();
    let bad = repo.commit(Some("HEAD"), &signature, &signature, "bad", &tree, &[&parent]).unwrap();
    let request = shared_types::bisect::BisectRequest {
        good: good.to_string(),
        bad: bad.to_string(),
        first_parent: false,
        paths: Vec::new(),
    };
    let state = engine_git::start_bisect(
        path.to_str().unwrap(),
        &request,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: None,
        graph_pages: None,
        history_index: None,
        review_store: None,
        code_index: None,
        history_hits: None,
        lore_servers: None,
    };
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let result = execute_read(
        scope,
        &scheduler,
        services,
        path,
        ReadOperation::BisectStates {},
        None,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap();
    let ReadResult::BisectStates(states) = result else {
        panic!("expected bisect states, got {result:?}")
    };
    assert!(states.iter().any(|entry| entry.worktree_path == state.worktree_path));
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
            engine_git::GraphPageStore::new(engine_git::GraphPageLimits::default()).unwrap(),
        ))),
        history_index: None,
        review_store: None,
        code_index: None,
        history_hits: None,
        lore_servers: None,
    };
    let target = DiffTarget::WorkdirToIndex;
    let file = execute_read(
        scope.clone(),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::DiffFile { target: target.clone(), path: "sample.txt".into() },
        None,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        ReadOperation::ResolveHeadState {},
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
        ReadOperation::ListSplitBlocks {},
        ReadOperation::ListUndoSteps {},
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap();
        assert!(result.matches(&operation));
        match result {
            ReadResult::IssuePrefixSources(_)
            | ReadResult::AutomaticFetchStatus(_)
            | ReadResult::MessageInsights(_)
            | ReadResult::MessageInsightsSample(_)
            | ReadResult::CommitMessageRules(_)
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
            | ReadResult::WaitingRebaseStep(_)
            | ReadResult::PreviewBranchIntegration(_)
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
            | ReadResult::ReleasePlan(_)
            | ReadResult::RejectedPush(_)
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
            | ReadResult::Archive(_)
            | ReadResult::ListFiles(_)
            | ReadResult::ReadObject(_)
            | ReadResult::BundleVerify(_)
            | ReadResult::ListTree(_)
            | ReadResult::GrepTree(_)
            | ReadResult::Describe(_)
            | ReadResult::FormattedCommits(_)
            | ReadResult::CodeSearch(_)
            | ReadResult::CodeIndexBuild(_)
            | ReadResult::FileBlame(_)
            | ReadResult::Changelog(_)
            | ReadResult::LfsFilesLeft(_)
            | ReadResult::LfsDownloadInfo(_)
            | ReadResult::ImageBlob(_)
            | ReadResult::SoundBlob(_)
            | ReadResult::UassetSummary(_)
            | ReadResult::TableText(_)
            | ReadResult::ReviewFileDiff(_)
            | ReadResult::ReviewFiles(_)
            | ReadResult::UnmergedBranches(_)
            | ReadResult::SubmoduleRefs(_)
            | ReadResult::HistorySearch(_)
            | ReadResult::LocalReviewSnapshot(_)
            | ReadResult::LocalReviewDiff(_)
            | ReadResult::GraphRefsPage(_)
            | ReadResult::ConfiguredPushTarget(_)
            | ReadResult::PublishPushTarget(_)
            | ReadResult::BranchPushTarget(_)
            | ReadResult::PushMappedRemote(_)
            | ReadResult::Discards(_)
            | ReadResult::PreviewBisect(_)
            | ReadResult::BisectStates(_)
            | ReadResult::PossibleBisectCommits(_)
            | ReadResult::LogPage { .. }
            | ReadResult::HistoryCut(_)
            | ReadResult::TagObject(_) => panic!("unexpected operation"),
            ReadResult::ListSplitBlocks(listing) => {
                assert!(listing.is_valid());
                assert_eq!(listing.blocks.len(), 1);
                assert_eq!(listing.blocks[0].path, "sample.txt");
            }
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
            ReadResult::Tags(tags) => assert!(tags.names.is_empty()),
            ReadResult::ResolveRevision(oid) => {
                assert_eq!(oid, repo.head().unwrap().target().unwrap().to_string())
            }
            ReadResult::ResolveHeadState((oid, branch)) => {
                assert_eq!(oid, Some(commit_sha.clone()));
                assert_eq!(branch.as_deref(), Some(repo.head().unwrap().shorthand().unwrap()));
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
            ReadResult::ListUndoSteps(listing) => {
                assert!(listing.entries.is_empty());
                assert!(listing.unreadable_entries.is_empty());
            }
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
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        paths: Vec::new(),
    };
    let stash = engine_git::save_stash(path.to_str().unwrap(), &request).unwrap();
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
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
