use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::task::Poll;
use std::time::Duration;

use shared_errors::Error;
use shared_types::DiffTarget;
use shared_types::{JobCancelRequest, JobCancellationReason, JobId, JobPhase};
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, JobLane, SchedulerLimits};
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read_in_lane,
    execute_read, execute_read_in_lane,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const DEADLINE: Duration = Duration::from_secs(10);
const CHANGE_TOKEN_HEX_LEN: usize = 40;
const ISOLATED_ADMISSION_CAPACITY: usize = 1;
const ISOLATED_RECORD_CAPACITY: usize = 2;
const ISOLATED_RESULT_BYTES: usize = 32 * 1024 * 1024;
const CONCURRENT_ADMISSION_CAPACITY: usize = 2;
const LINKED_REFRESH_EXCLUSION_POLLS: usize = 32;

type Held = (
    tokio::task::JoinHandle<Result<(), Error>>,
    tokio::sync::oneshot::Receiver<()>,
    mpsc::Sender<()>,
);

fn job(name: &str) -> JobId {
    JobId { query_key: name.to_owned(), sequence: 1 }
}

fn hold(scheduler: GitScheduler, kind: GitOperationKind, repository: Option<&str>) -> Held {
    let repository = repository.map(PathBuf::from);
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let handle = tokio::spawn(async move {
        scheduler
            .run(
                kind,
                repository,
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |context| {
                    context.checkpoint()?;
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE * 3).unwrap();
                    context.checkpoint()?;
                    Ok(())
                },
            )
            .await
    });
    (handle, started, release)
}

async fn hold_started(
    scheduler: &GitScheduler,
    kind: GitOperationKind,
    repository: Option<&str>,
) -> (tokio::task::JoinHandle<Result<(), Error>>, mpsc::Sender<()>) {
    let (handle, started, release) = hold(scheduler.clone(), kind, repository);
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    (handle, release)
}

async fn assert_pending<T>(future: std::pin::Pin<&mut impl Future<Output = T>>) {
    let mut future = future;
    poll_fn(|context| {
        assert!(future.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
}

async fn interactive_read_during_background_submission(
    background_kind: GitOperationKind,
    interactive: impl FnOnce(&Path) -> ReadOperation,
) -> ReadResult {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: ISOLATED_ADMISSION_CAPACITY,
        records: ISOLATED_RECORD_CAPACITY,
        result_bytes: ISOLATED_RESULT_BYTES,
    })
    .unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    let background_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        background_scheduler
            .run_read_in_lane(
                background_kind,
                JobLane::Background,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE * 3).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let read = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope,
            &scheduler,
            ReadServices::default(),
            path.clone(),
            interactive(&path),
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await;
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    read.expect("interactive read completes while background read is held").unwrap()
}

#[tokio::test]
async fn background_bulk_worktree_states_does_not_delay_selected_worktree_state() {
    let result = interactive_read_during_background_submission(GitOperationKind::Read, |path| {
        ReadOperation::WorktreeState { worktree_path: path.to_str().unwrap().to_owned() }
    })
    .await;
    assert!(result.into_get_worktree_state().is_ok());
}

#[tokio::test]
async fn background_commit_graph_does_not_delay_interactive_diff_files() {
    let result = interactive_read_during_background_submission(GitOperationKind::HeavyRead, |_| {
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false }
    })
    .await;
    assert!(result.into_diff_files().is_ok());
}

#[tokio::test]
async fn diff_file_list_has_a_bounded_slot_separate_from_status() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: ISOLATED_ADMISSION_CAPACITY,
        records: ISOLATED_RECORD_CAPACITY + 1,
        result_bytes: ISOLATED_RESULT_BYTES,
    })
    .unwrap();
    let (held, release) =
        hold_started(&scheduler, GitOperationKind::DiffFiles, Some(common.to_str().unwrap())).await;
    let waiting_id = job("second-diff-file-list");
    let mut waiting = Box::pin(scheduler.run(
        GitOperationKind::DiffFiles,
        Some(common),
        Some(waiting_id.clone()),
        |_| Ok(()),
    ));
    assert_pending(waiting.as_mut()).await;
    assert_eq!(scheduler.poll(&waiting_id).unwrap().phase, JobPhase::Queued);
    let status = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope,
            &scheduler,
            ReadServices::default(),
            path,
            ReadOperation::Status {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("status completes while a file list holds its slot")
    .unwrap();
    assert!(matches!(status, ReadResult::Status(_)));
    assert_eq!(scheduler.poll(&waiting_id).unwrap().phase, JobPhase::Queued);
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, waiting).await.unwrap().unwrap();
}

#[tokio::test]
async fn explicit_background_lane_admits_bulk_and_graph_reads_while_interactive_slots_are_held() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let database = Arc::new(store::open_or_create(&root.path().join("cache.redb")).unwrap());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: Some(Arc::new(GraphCacheService::new(database).unwrap())),
        graph_pages: None,
        history_index: None,
        review_store: None,
    };
    for kind in [GitOperationKind::Read, GitOperationKind::HeavyRead] {
        let scheduler = GitScheduler::new(SchedulerLimits {
            admitted: ISOLATED_ADMISSION_CAPACITY,
            records: ISOLATED_RECORD_CAPACITY,
            result_bytes: ISOLATED_RESULT_BYTES,
        })
        .unwrap();
        let (held, release) = hold_started(&scheduler, kind, Some(common.to_str().unwrap())).await;
        let operation = if kind == GitOperationKind::Read {
            ReadOperation::WorktreeStates { paths: vec![path.to_str().unwrap().to_owned()] }
        } else {
            ReadOperation::CommitGraph { seed_filter: None }
        };
        let background = tokio::time::timeout(
            DEADLINE,
            execute_read_in_lane(
                Arc::clone(&scope),
                &scheduler,
                services.clone(),
                path.clone(),
                workspace_runtime::reads::LaneReadRequest {
                    operation,
                    job: None,
                    environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                    lane: JobLane::Background,
                },
            ),
        )
        .await;
        release.send(()).unwrap();
        held.await.unwrap().unwrap();
        let result = background.expect("background read bypasses interactive admission").unwrap();
        if kind == GitOperationKind::Read {
            assert!(result.into_get_worktree_states().is_ok());
        } else {
            assert!(result.into_commit_graph().is_ok());
        }
    }
}

#[tokio::test]
async fn admitted_remote_reads_use_the_requested_background_lane() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let admission = Arc::new(scope.admit(&path).unwrap());
    let common = admission.common().to_path_buf();
    let database = Arc::new(store::open_or_create(&root.path().join("cache.redb")).unwrap());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: Some(Arc::new(GraphCacheService::new(database).unwrap())),
        graph_pages: None,
        history_index: None,
        review_store: None,
    };
    for operation in [
        ReadOperation::CommitGraph { seed_filter: None },
        ReadOperation::WorktreeStates { paths: vec![path.to_str().unwrap().to_owned()] },
    ] {
        let scheduler = GitScheduler::new(SchedulerLimits {
            admitted: ISOLATED_ADMISSION_CAPACITY,
            records: ISOLATED_RECORD_CAPACITY,
            result_bytes: ISOLATED_RESULT_BYTES,
        })
        .unwrap();
        let (held, release) =
            hold_started(&scheduler, GitOperationKind::Read, Some(common.to_str().unwrap())).await;
        let result = tokio::time::timeout(
            DEADLINE,
            execute_admitted_read_in_lane(
                ReadAuthority::new(
                    Arc::clone(&scope),
                    Arc::clone(&admission),
                    HistoryOwner::in_process(),
                ),
                &scheduler,
                services.clone(),
                workspace_runtime::reads::LaneReadRequest {
                    operation,
                    job: None,
                    environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                    lane: JobLane::Background,
                },
                || Ok(()),
            ),
        )
        .await;
        release.send(()).unwrap();
        held.await.unwrap().unwrap();
        assert!(result.expect("remote background read bypasses interactive admission").is_ok());
    }
}

fn fixture_repository(path: &Path) -> git2::Oid {
    let repo = git2::Repository::init(path).unwrap();
    std::fs::write(path.join("sample.txt"), "line\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("sample.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let oid = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "fixture", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    oid
}

#[tokio::test]
async fn background_overlap_does_not_hold_worktree_state_diff_list_or_refresh_admission() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: ISOLATED_ADMISSION_CAPACITY,
        records: ISOLATED_RECORD_CAPACITY,
        result_bytes: ISOLATED_RESULT_BYTES,
    })
    .unwrap();
    let database = Arc::new(store::open_or_create(&root.path().join("cache.redb")).unwrap());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: Some(Arc::new(GraphCacheService::new(database).unwrap())),
        graph_pages: None,
        history_index: None,
        review_store: None,
    };
    let (overlap, release) =
        hold_started(&scheduler, GitOperationKind::BackgroundRead, Some(common.to_str().unwrap()))
            .await;
    let state = tokio::time::timeout(
        DEADLINE,
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::WorktreeState { worktree_path: path.to_str().unwrap().to_owned() },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("worktree state read completes while overlap is held")
    .unwrap()
    .into_get_worktree_state()
    .unwrap();
    assert_eq!(state.worktree.path, path.to_str().unwrap());

    let files = tokio::time::timeout(
        DEADLINE,
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("diff list read completes while overlap is held")
    .unwrap()
    .into_diff_files()
    .unwrap();
    assert!(files.is_empty());

    let token = tokio::time::timeout(
        DEADLINE,
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::ChangeToken {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("refresh read completes while overlap is held")
    .unwrap()
    .into_change_token()
    .unwrap();
    assert_eq!(token.len(), CHANGE_TOKEN_HEX_LEN);

    let graph = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope,
            &scheduler,
            services,
            path,
            ReadOperation::CommitGraph { seed_filter: None },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("graph refresh completes while overlap is held")
    .unwrap()
    .into_commit_graph()
    .unwrap();
    assert_eq!(graph.len(), 1);

    release.send(()).unwrap();
    overlap.await.unwrap().unwrap();
}

#[tokio::test]
async fn background_review_fetch_allows_repository_reads_and_excludes_other_mutations() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: CONCURRENT_ADMISSION_CAPACITY,
        records: CONCURRENT_ADMISSION_CAPACITY,
        result_bytes: ISOLATED_RESULT_BYTES,
    })
    .unwrap();
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: None,
        graph_pages: None,
        history_index: None,
        review_store: None,
    };
    let (fetch, release) = hold_started(
        &scheduler,
        GitOperationKind::BackgroundTransportMutation,
        Some(common.to_str().unwrap()),
    )
    .await;
    let mut mutation = Box::pin(scheduler.run(
        GitOperationKind::Mutation,
        Some(common.clone()),
        Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
        |_| Ok(()),
    ));
    assert_pending(mutation.as_mut()).await;

    let state = tokio::time::timeout(
        DEADLINE,
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::WorktreeState { worktree_path: path.to_str().unwrap().to_owned() },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("worktree state completes during background review fetch")
    .unwrap()
    .into_get_worktree_state()
    .unwrap();
    assert_eq!(state.worktree.path, path.to_str().unwrap());

    let files = tokio::time::timeout(
        DEADLINE,
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("diff list completes during background review fetch")
    .unwrap()
    .into_diff_files()
    .unwrap();
    assert!(files.is_empty());

    let token = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope,
            &scheduler,
            services,
            path,
            ReadOperation::ChangeToken {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("refresh completes during background review fetch")
    .unwrap()
    .into_change_token()
    .unwrap();
    assert_eq!(token.len(), CHANGE_TOKEN_HEX_LEN);

    release.send(()).unwrap();
    fetch.await.unwrap().unwrap();
    tokio::time::timeout(DEADLINE, mutation).await.unwrap().unwrap();
}

#[tokio::test]
async fn change_token_and_initial_commit_graph_execute_while_ordinary_reads_saturate_the_pool() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let head = fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let database = Arc::new(store::open_or_create(&root.path().join("cache.redb")).unwrap());
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: Some(Arc::new(GraphCacheService::new(database).unwrap())),
        graph_pages: None,
        history_index: None,
        review_store: None,
    };

    let mut holders = Vec::new();
    let capacity = scheduler.interactive_read_capacity();
    for index in 0..capacity {
        let name = format!("scan-{index}");
        holders.push(hold_started(&scheduler, GitOperationKind::Read, Some(&name)).await);
    }
    assert_eq!(holders.len(), capacity);
    let mut status = Box::pin(execute_read(
        scope.clone(),
        &scheduler,
        services.clone(),
        path.clone(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ));
    assert_pending(status.as_mut()).await;

    let token = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope.clone(),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::ChangeToken {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("change token must not wait for the ordinary read pool")
    .unwrap()
    .into_change_token()
    .unwrap();
    assert_eq!(token.len(), CHANGE_TOKEN_HEX_LEN);

    let graph = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope.clone(),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::CommitGraph { seed_filter: None },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .expect("initial commit graph must not wait for the ordinary read pool")
    .unwrap()
    .into_commit_graph()
    .unwrap();
    assert_eq!(graph.len(), 1);
    assert_eq!(graph[0].sha, head.to_string());
    assert_pending(status.as_mut()).await;

    for (_, release) in &holders {
        release.send(()).unwrap();
    }
    for (handle, _) in holders {
        handle.await.unwrap().unwrap();
    }
    let status = tokio::time::timeout(DEADLINE, status).await.unwrap().unwrap();
    assert_eq!(status.into_status().unwrap().head.as_deref(), Some("main"));
}

#[tokio::test]
async fn change_token_stays_queued_behind_an_active_mutation_on_the_same_repository() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let services = ReadServices {
        remote_credentials: None,
        graph_cache: None,
        graph_pages: None,
        history_index: None,
        review_store: None,
    };

    let (mutation, release) =
        hold_started(&scheduler, GitOperationKind::Mutation, Some(common.to_str().unwrap())).await;
    let actual = job("change-token-actual");
    let mut token = Box::pin(execute_read(
        scope.clone(),
        &scheduler,
        services,
        path.clone(),
        ReadOperation::ChangeToken {},
        Some(actual.clone()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ));
    let queued = tokio::time::timeout(
        DEADLINE,
        poll_fn(|context| {
            assert!(token.as_mut().poll(context).is_pending(), "token ran during the mutation");
            match scheduler.poll(&actual) {
                Ok(progress) => Poll::Ready(progress.phase),
                Err(Error::JobNotFound { .. }) => {
                    context.waker().wake_by_ref();
                    Poll::Pending
                }
                Err(error) => panic!("unexpected poll failure: {error:?}"),
            }
        }),
    )
    .await
    .expect("actual change token job must reach the scheduler while the mutation is held");
    assert!(matches!(queued, JobPhase::Queued));

    release.send(()).unwrap();
    mutation.await.unwrap().unwrap();
    let token = tokio::time::timeout(DEADLINE, token)
        .await
        .expect("change token must run once the mutation releases the repository")
        .unwrap()
        .into_change_token()
        .unwrap();
    assert_eq!(token.len(), CHANGE_TOKEN_HEX_LEN);
}

#[tokio::test]
async fn linked_worktree_change_token_waits_for_common_directory_mutation() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main");
    let linked = root.path().join("linked");
    fixture_repository(&main);
    git2::Repository::open(&main).unwrap().worktree("linked", &linked, None).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&main).unwrap();
    scope.grant_repository_identity(identity, &main, GrantSource::UserDialog).unwrap();
    let common = scope.admit(&main).unwrap().common().to_path_buf();
    scope.grant_linked_worktree(&common, &linked).unwrap();
    assert_ne!(linked, common);
    assert_eq!(scope.admit(&linked).unwrap().common(), common);

    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let (mutation, release) =
        hold_started(&scheduler, GitOperationKind::Mutation, Some(common.to_str().unwrap())).await;
    let actual = job("linked-change-token");
    let mut token = Box::pin(execute_read(
        scope,
        &scheduler,
        ReadServices::default(),
        linked,
        ReadOperation::ChangeToken {},
        Some(actual.clone()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ));
    let queued = tokio::time::timeout(
        DEADLINE,
        poll_fn(|context| {
            match token.as_mut().poll(context) {
                Poll::Pending => {}
                Poll::Ready(value) => panic!("linked change token ran during mutation: {value:?}"),
            }
            match scheduler.poll(&actual) {
                Ok(progress) => Poll::Ready(progress.phase),
                Err(Error::JobNotFound { .. }) => {
                    context.waker().wake_by_ref();
                    Poll::Pending
                }
                Err(error) => panic!("unexpected poll failure: {error:?}"),
            }
        }),
    )
    .await
    .expect("linked change token must reach the scheduler while mutation is held");
    assert!(matches!(queued, JobPhase::Queued));

    for _ in 0..LINKED_REFRESH_EXCLUSION_POLLS {
        assert_pending(token.as_mut()).await;
        assert!(matches!(scheduler.poll(&actual).unwrap().phase, JobPhase::Queued));
        tokio::task::yield_now().await;
    }

    release.send(()).unwrap();
    mutation.await.unwrap().unwrap();
    let token = tokio::time::timeout(DEADLINE, token)
        .await
        .expect("linked change token must complete after mutation releases")
        .unwrap()
        .into_change_token()
        .unwrap();
    assert_eq!(token.len(), CHANGE_TOKEN_HEX_LEN);
}

#[tokio::test]
async fn refresh_lane_shutdown_cancels_queued_waiters_and_rejects_new_refreshes() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (first, release_first) =
        hold_started(&scheduler, GitOperationKind::Refresh, Some("a")).await;
    let (second, release_second) =
        hold_started(&scheduler, GitOperationKind::Refresh, Some("b")).await;
    let mut same_repository = Box::pin(scheduler.run(
        GitOperationKind::Refresh,
        Some(PathBuf::from("a")),
        Some(job("shutdown-refresh-a-queued")),
        |_| -> Result<(), Error> { panic!("shutdown same-repository refresh executed") },
    ));
    let mut global_waiter = Box::pin(scheduler.run(
        GitOperationKind::Refresh,
        Some(PathBuf::from("c")),
        Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
        |_| -> Result<(), Error> { panic!("shutdown global refresh waiter executed") },
    ));
    assert_pending(same_repository.as_mut()).await;
    assert_pending(global_waiter.as_mut()).await;

    scheduler.shutdown().unwrap();
    assert!(matches!(same_repository.await, Err(Error::JobCancelled { .. })));
    assert!(matches!(global_waiter.await, Err(Error::JobCancelled { .. })));
    let rejected = tokio::time::timeout(
        DEADLINE,
        scheduler.run(
            GitOperationKind::Refresh,
            Some(PathBuf::from("d")),
            Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
            |_| -> Result<(), Error> { panic!("refresh submitted after shutdown executed") },
        ),
    )
    .await
    .expect("a refresh submitted after shutdown must fail promptly");
    assert!(rejected.is_err());

    release_first.send(()).unwrap();
    release_second.send(()).unwrap();
    assert!(matches!(first.await.unwrap(), Err(Error::JobCancelled { .. })));
    assert!(matches!(second.await.unwrap(), Err(Error::JobCancelled { .. })));
}

#[tokio::test]
async fn refresh_without_repository_never_enters_the_legacy_mutation_slot() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (legacy, release) = hold_started(&scheduler, GitOperationKind::Mutation, None).await;
    let queued = job("legacy-queued");
    let mut fenced = Box::pin(scheduler.run(
        GitOperationKind::Mutation,
        None,
        Some(queued.clone()),
        |_| -> Result<(), Error> { panic!("fenced legacy mutation executed") },
    ));
    assert_pending(fenced.as_mut()).await;
    assert!(matches!(scheduler.poll(&queued).unwrap().phase, JobPhase::Queued));

    let admitted = tokio::time::timeout(
        DEADLINE,
        scheduler.run(
            GitOperationKind::Refresh,
            None,
            Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
            |_| Ok(11),
        ),
    )
    .await
    .expect("refresh admission must not contend with the legacy mutation slot")
    .unwrap();
    assert_eq!(admitted, 11);

    scheduler
        .cancel(&JobCancelRequest { job: queued, reason: JobCancellationReason::RequestedByUser })
        .unwrap();
    assert!(matches!(fenced.await, Err(Error::JobCancelled { .. })));
    release.send(()).unwrap();
    legacy.await.unwrap().unwrap();
}

#[tokio::test]
async fn refresh_lane_is_bounded_per_repository_and_globally_with_queued_cancellation() {
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (first, release_first) =
        hold_started(&scheduler, GitOperationKind::Refresh, Some("a")).await;
    let same = job("refresh-a-queued");
    let mut same_repository = Box::pin(scheduler.run(
        GitOperationKind::Refresh,
        Some(PathBuf::from("a")),
        Some(same.clone()),
        |_| -> Result<(), Error> { panic!("cancelled same-repository refresh executed") },
    ));
    assert_pending(same_repository.as_mut()).await;

    let other = tokio::time::timeout(
        DEADLINE,
        scheduler.run(
            GitOperationKind::Refresh,
            Some(PathBuf::from("b")),
            Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
            |_| Ok(5),
        ),
    )
    .await
    .expect("another repository's refresh must run while a holds its slot")
    .unwrap();
    assert_eq!(other, 5);

    let (second, release_second) =
        hold_started(&scheduler, GitOperationKind::Refresh, Some("b")).await;
    let global = job("refresh-c-queued");
    let mut third_repository = Box::pin(scheduler.run(
        GitOperationKind::Refresh,
        Some(PathBuf::from("c")),
        Some(global.clone()),
        |_| -> Result<(), Error> { panic!("cancelled global refresh waiter executed") },
    ));
    assert_pending(third_repository.as_mut()).await;

    let ordinary = tokio::time::timeout(
        DEADLINE,
        scheduler.run(
            GitOperationKind::Read,
            Some(PathBuf::from("c")),
            Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
            |_| Ok(3),
        ),
    )
    .await
    .expect("ordinary reads must not share the refresh lane")
    .unwrap();
    assert_eq!(ordinary, 3);

    for id in [same, global] {
        scheduler
            .cancel(&JobCancelRequest { job: id, reason: JobCancellationReason::RequestedByUser })
            .unwrap();
    }
    assert!(matches!(same_repository.await, Err(Error::JobCancelled { .. })));
    assert!(matches!(third_repository.await, Err(Error::JobCancelled { .. })));
    release_first.send(()).unwrap();
    release_second.send(()).unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
}
