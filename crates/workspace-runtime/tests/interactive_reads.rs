use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use shared_types::DiffTarget;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, INTERACTIVE_READ_BUDGET, JobLane};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const REMOTE_COUNT: usize = 53;
const BRANCH_COUNT: usize = 64;
const FIXTURE_FILE: &str = "dirty.txt";
const REMOTE_URL: &str = "https://example.test/fixture";

fn fixture(path: &Path) {
    let repo = git2::Repository::init(path).unwrap();
    std::fs::write(path.join(FIXTURE_FILE), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FIXTURE_FILE)).unwrap();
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

#[tokio::test]
async fn interactive_reads_finish_under_budget_while_analysis_holds_its_lane() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let scheduler = GitScheduler::default();
    let operations = [
        ReadOperation::Status {},
        ReadOperation::Diff { target: DiffTarget::WorkdirToIndex },
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
        ReadOperation::DiffFile {
            target: DiffTarget::WorkdirToIndex,
            path: FIXTURE_FILE.to_owned(),
        },
        ReadOperation::ChangeToken {},
    ];
    assert_eq!(operations.len(), 5);
    for operation in &operations {
        read(Arc::clone(&scope), &scheduler, path.clone(), operation.clone()).await;
    }
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let background = scheduler.clone();
    let held = tokio::spawn(async move {
        background
            .run_read_in_lane(
                GitOperationKind::BackgroundRead,
                JobLane::Background,
                Some(common),
                None,
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv().unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    for operation in operations {
        let label = format!("{operation:?}");
        let started = Instant::now();
        read(Arc::clone(&scope), &scheduler, path.clone(), operation).await;
        let elapsed = started.elapsed();
        assert!(elapsed < INTERACTIVE_READ_BUDGET, "{label}: {elapsed:?}");
    }
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
}

#[tokio::test]
async fn identical_interactive_refreshes_share_one_execution() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::default();
    let (first, second) = tokio::join!(
        read(Arc::clone(&scope), &scheduler, path.clone(), ReadOperation::Status {}),
        read(scope, &scheduler, path, ReadOperation::Status {}),
    );
    assert!(matches!(first, ReadResult::Status(_)));
    assert!(matches!(second, ReadResult::Status(_)));
    assert_eq!(scheduler.submitted_job_count(), 2);
}

#[tokio::test]
async fn newer_refresh_supersedes_queued_work_for_the_same_query() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use shared_errors::Error;
    use shared_types::{JobId, JobPhase};

    let scheduler = GitScheduler::default();
    let mut holders = Vec::new();
    let mut releases = Vec::new();
    let capacity = scheduler.interactive_read_capacity();
    for _ in 0..capacity {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, waiting) = mpsc::channel();
        let held_scheduler = scheduler.clone();
        holders.push(tokio::spawn(async move {
            held_scheduler
                .run(GitOperationKind::Refresh, None, None, move |_| {
                    entered.send(()).unwrap();
                    waiting.recv().unwrap();
                    Ok(())
                })
                .await
        }));
        releases.push(release);
        started.await.unwrap();
    }
    assert_eq!(holders.len(), capacity);
    let executed = Arc::new(AtomicUsize::new(0));
    let key = "refresh:dirty.txt".to_owned();
    let old_id = JobId { query_key: key.clone(), sequence: 1 };
    let newer_id = JobId { query_key: key, sequence: 2 };
    let first_scheduler = scheduler.clone();
    let first_count = Arc::clone(&executed);
    let old_job = old_id.clone();
    let old = tokio::spawn(async move {
        first_scheduler
            .run(GitOperationKind::Refresh, None, Some(old_job), move |_| {
                first_count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if matches!(scheduler.poll(&old_id), Ok(progress) if progress.phase == JobPhase::Queued)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let newer_scheduler = scheduler.clone();
    let newer_count = Arc::clone(&executed);
    let newer = tokio::spawn(async move {
        newer_scheduler
            .run(GitOperationKind::Refresh, None, Some(newer_id), move |_| {
                newer_count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if matches!(scheduler.poll(&old_id), Ok(progress) if matches!(progress.phase, JobPhase::Cancelled { .. })) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for release in releases {
        release.send(()).unwrap();
    }
    for holder in holders {
        holder.await.unwrap().unwrap();
    }
    assert!(matches!(old.await.unwrap(), Err(Error::JobCancelled { .. })));
    newer.await.unwrap().unwrap();
    assert_eq!(executed.load(Ordering::SeqCst), 1);
}
