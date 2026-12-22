use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use shared_types::DiffTarget;
use shared_types::JobId;
use shared_types::JobPhase;
use workspace_runtime::jobs::GitOperationKind;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::jobs::SchedulerLimits;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::reads::ReadResult;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::reads::execute_read;
use workspace_runtime::repository_scope::GrantSource;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const REMOTE_COUNT: usize = 53;
const BRANCH_COUNT: usize = 64;
const TRACKED_FILE_COUNT: usize = 5_000;
const NESTED_DIRECTORY_COUNT: usize = 50;
const FIXTURE_FILE: &str = "dirty.txt";
const REMOTE_URL: &str = "https://example.test/fixture";
const READ_DEADLINE: Duration = Duration::from_secs(10);
const EXECUTING_DIFF_BYTES: usize = 64 * 1024 * 1024;

fn fixture(path: &Path) {
    let repo = git2::Repository::init(path).unwrap();
    std::fs::write(path.join(FIXTURE_FILE), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FIXTURE_FILE)).unwrap();
    for number in 0..TRACKED_FILE_COUNT {
        let directory = path.join(format!("nested-{}", number % NESTED_DIRECTORY_COUNT));
        std::fs::create_dir_all(&directory).unwrap();
        let file = format!("tracked-{number}.txt");
        std::fs::write(directory.join(&file), "unchanged\n").unwrap();
        index
            .add_path(Path::new(&format!("nested-{}/{}", number % NESTED_DIRECTORY_COUNT, file)))
            .unwrap();
    }
    assert_eq!(index.len(), TRACKED_FILE_COUNT + 1);
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let head = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    for number in 0..REMOTE_COUNT {
        repo.remote(&format!("remote-{number}"), REMOTE_URL).unwrap();
    }
    for number in 0..BRANCH_COUNT {
        repo.reference(&format!("refs/heads/branch-{number}"), head, false, "fixture").unwrap();
    }
    assert_eq!(repo.remotes().unwrap().len(), REMOTE_COUNT);
    assert!(repo.branches(Some(git2::BranchType::Local)).unwrap().count() >= BRANCH_COUNT);
    std::fs::write(path.join(FIXTURE_FILE), "changed\n").unwrap();
}

fn scope(path: &Path) -> Arc<RepositoryScope> {
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(path).unwrap();
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    scope
}

async fn read(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: ReadOperation,
) -> ReadResult {
    execute_read(
        scope,
        scheduler,
        ReadServices::default(),
        path,
        operation,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
}

async fn read_with_job(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: ReadOperation,
    job: JobId,
) -> ReadResult {
    execute_read(
        scope,
        scheduler,
        ReadServices::default(),
        path,
        operation,
        Some(job),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn same_query_key_loads_in_two_repositories_both_succeed() {
    let root = tempfile::tempdir().unwrap();
    let first_path = root.path().join("first");
    let second_path = root.path().join("second");
    git2::Repository::init(&first_path).unwrap();
    git2::Repository::init(&second_path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for path in [&first_path, &second_path] {
        let identity = repository_identity_from_directory(path).unwrap();
        scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    }
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: 3,
        ..SchedulerLimits::default()
    })
    .unwrap();
    let key = "shared-status-load";
    let first_job = JobId { query_key: key.to_owned(), sequence: 2 };
    let second_job = JobId { query_key: key.to_owned(), sequence: 1 };
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held_path = first_path.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Read,
                Some(held_path),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(READ_DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    let first_scheduler = scheduler.clone();
    let first_scope = Arc::clone(&scope);
    let first_id = first_job.clone();
    let first = tokio::spawn(async move {
        read_with_job(first_scope, &first_scheduler, first_path, ReadOperation::Status {}, first_id)
            .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&first_job), Ok(progress) if progress.phase == JobPhase::Queued)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let second_scheduler = scheduler.clone();
    let second_id = second_job.clone();
    let second = tokio::spawn(async move {
        read_with_job(scope, &second_scheduler, second_path, ReadOperation::Status {}, second_id)
            .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&second_job), Ok(progress) if progress.phase == JobPhase::Queued)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    let first = first.await.unwrap();
    let second = second.await.unwrap();
    assert!(matches!(first, ReadResult::Status(_)));
    assert!(matches!(second, ReadResult::Status(_)));
}

#[tokio::test]
async fn completed_status_and_diff_reads_observe_edits_before_watch_notification() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let status = read(Arc::clone(&scope), &scheduler, path.clone(), ReadOperation::Status {})
        .await
        .into_status()
        .unwrap();
    let files = read(
        Arc::clone(&scope),
        &scheduler,
        path.clone(),
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
    )
    .await
    .into_diff_files()
    .unwrap();
    assert!(!status.entries.is_empty());
    assert!(!files.is_empty());
    std::fs::write(path.join(FIXTURE_FILE), "original\n").unwrap();
    let status = read(Arc::clone(&scope), &scheduler, path.clone(), ReadOperation::Status {})
        .await
        .into_status()
        .unwrap();
    let files = read(
        Arc::clone(&scope),
        &scheduler,
        path.clone(),
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
    )
    .await
    .into_diff_files()
    .unwrap();
    assert!(status.entries.is_empty());
    assert!(files.is_empty());
    let previous_head = status.head_sha;
    let repository = git2::Repository::open(&path).unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    let current =
        read(scope, &scheduler, path, ReadOperation::Status {}).await.into_status().unwrap();
    assert_ne!(current.head_sha, previous_head);
}

#[tokio::test]
async fn a_read_issued_after_an_edit_does_not_join_an_executing_diff() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    std::fs::write(path.join(FIXTURE_FILE), vec![b'x'; EXECUTING_DIFF_BYTES]).unwrap();
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first_scope = Arc::clone(&scope);
    let first_path = path.clone();
    let first_scheduler = scheduler.clone();
    let running = JobId { query_key: "editing-diff-first".to_owned(), sequence: 1 };
    let first_job = running.clone();
    let first = tokio::spawn(async move {
        read_with_job(
            first_scope,
            &first_scheduler,
            first_path,
            ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
            first_job,
        )
        .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        loop {
            if matches!(scheduler.poll(&running), Ok(progress) if progress.phase == JobPhase::Running)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!first.is_finished());
    std::fs::write(path.join(FIXTURE_FILE), "original\n").unwrap();
    let current = read(
        scope,
        &scheduler,
        path,
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
    )
    .await
    .into_diff_files()
    .unwrap();
    assert!(current.is_empty());

    first.await.unwrap();
}
