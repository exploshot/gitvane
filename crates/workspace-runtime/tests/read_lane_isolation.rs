use shared_errors::Error;
use shared_types::DiffTarget;
use shared_types::{JobId, JobPhase};
use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::task::Poll;
use std::time::Duration;
use workspace_runtime::jobs::{
    GitOperationKind, GitScheduler, JobLane, REPOSITORY_READ_CAPACITY, SchedulerLimits,
};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const DEADLINE: Duration = Duration::from_secs(10);
const CHANGE_TOKEN_HEX_LEN: usize = 40;
const ISOLATED_ADMISSION_CAPACITY: usize = 1;
const ISOLATED_RECORD_CAPACITY: usize = 2;
const ISOLATED_RESULT_BYTES: usize = 32 * 1024 * 1024;
const CONCURRENT_ADMISSION_CAPACITY: usize = 2;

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
    let sequence = workspace_runtime::jobs::issue_job_sequence().expect("job sequence");
    let held_job =
        workspace_runtime::jobs::named_job(&format!("test-held-job-{sequence}")).expect("test job");
    let handle = tokio::spawn(async move {
        scheduler
            .run(kind, repository, Some(held_job), move |context| {
                context.checkpoint()?;
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE * 3).unwrap();
                context.checkpoint()?;
                Ok(())
            })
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        code_index: None,
        history_hits: None,
        lore_servers: None,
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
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
        code_index: None,
        history_hits: None,
        lore_servers: None,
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
        engine_git::GitEnvironmentPolicy::ScrubInherited,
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
async fn listings_and_state_reads_start_while_general_and_heavy_reads_of_a_repository_run() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    fixture_repository(&path);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let mut held = Vec::new();
    for _ in 0..REPOSITORY_READ_CAPACITY {
        held.push(hold_started(&scheduler, GitOperationKind::Read, path.to_str()).await);
    }
    held.push(hold_started(&scheduler, GitOperationKind::HeavyRead, path.to_str()).await);
    assert!(held.len() > REPOSITORY_READ_CAPACITY);

    for operation in [
        ReadOperation::Worktrees {},
        ReadOperation::IssuePrefixSources {},
        ReadOperation::ListUndoSteps {},
        ReadOperation::BranchRefs {},
        ReadOperation::Remotes {},
        ReadOperation::Stashes {},
        ReadOperation::InProgressOperations {},
        ReadOperation::WaitingRebaseStep {},
    ] {
        tokio::time::timeout(
            DEADLINE,
            execute_read(
                Arc::clone(&scope),
                &scheduler,
                ReadServices::default(),
                path.clone(),
                operation,
                None,
                engine_git::GitEnvironmentPolicy::ScrubInherited,
            ),
        )
        .await
        .expect("listing or state read runs while general and heavy reads are held")
        .unwrap();
    }

    for (handle, release) in held {
        release.send(()).unwrap();
        handle.await.unwrap().unwrap();
    }
}
