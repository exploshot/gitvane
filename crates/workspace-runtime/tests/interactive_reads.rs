use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use shared_types::DiffTarget;
use shared_types::{JobId, JobPhase};
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, INTERACTIVE_READ_BUDGET};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const REMOTE_COUNT: usize = 53;
const BRANCH_COUNT: usize = 64;
const TRACKED_FILE_COUNT: usize = 5_000;
const NESTED_DIRECTORY_COUNT: usize = 50;
const FIXTURE_FILE: &str = "dirty.txt";
const REMOTE_URL: &str = "https://example.test/fixture";
const READ_DEADLINE: Duration = Duration::from_secs(10);
const EXECUTING_DIFF_BYTES: usize = 64 * 1024 * 1024;
const EXECUTION_START_SETTLE: Duration = Duration::from_millis(5);
const TIMED_INTERACTIVE_OPERATION_COUNT: usize = 2;
const SLOW_JOB_TEST_CHILD: &str = "GITVANE_SLOW_ADMISSION_TEST_CHILD";
const SLOW_JOB_QUERY_KEY: &str = "admission-slow-status";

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
async fn identical_interactive_refreshes_share_one_execution() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (first, second) = tokio::join!(
        read(Arc::clone(&scope), &scheduler, path.clone(), ReadOperation::Status {}),
        read(scope, &scheduler, path, ReadOperation::Status {}),
    );
    assert!(matches!(first, ReadResult::Status(_)));
    assert!(matches!(second, ReadResult::Status(_)));
    assert_eq!(scheduler.submitted_job_count(), 2);
}

#[tokio::test]
async fn distinct_job_ids_join_a_queued_read_and_receive_the_same_result() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let capacity = scheduler.interactive_read_capacity();
    let mut holders = Vec::new();
    let mut releases = Vec::new();
    for _ in 0..capacity {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, waiting) = mpsc::channel();
        let held = scheduler.clone();
        holders.push(tokio::spawn(async move {
            held.run(GitOperationKind::Read, None, None, move |_| {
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
    let first_id = JobId { query_key: "queued-shared-read".to_owned(), sequence: 1 };
    let second_id = JobId { query_key: "queued-shared-read".to_owned(), sequence: 2 };
    let first = {
        let scope = Arc::clone(&scope);
        let scheduler = scheduler.clone();
        let path = path.clone();
        let job = first_id.clone();
        tokio::spawn(async move {
            read_with_job(scope, &scheduler, path, ReadOperation::Status {}, job).await
        })
    };
    tokio::time::timeout(READ_DEADLINE, async {
        while scheduler.submitted_job_count() == capacity {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let second = {
        let scheduler = scheduler.clone();
        let path = path.clone();
        let job = second_id.clone();
        tokio::spawn(async move {
            read_with_job(scope, &scheduler, path, ReadOperation::Status {}, job).await
        })
    };
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&second_id), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(scheduler.submitted_job_count(), capacity + 1);
    for release in releases {
        release.send(()).unwrap();
    }
    for holder in holders {
        holder.await.unwrap().unwrap();
    }
    let first_result = first.await.unwrap();
    let second_result = second.await.unwrap();
    assert_eq!(
        serde_json::to_value(first_result).unwrap(),
        serde_json::to_value(second_result).unwrap()
    );
    assert_eq!(scheduler.submitted_job_count(), capacity + 2);
    assert_eq!(scheduler.poll(&first_id).unwrap().phase, JobPhase::Succeeded);
    assert_eq!(scheduler.poll(&second_id).unwrap().phase, JobPhase::Succeeded);
}

#[tokio::test]
async fn interactive_status_and_diff_reads_meet_budget_with_background_lane_occupied() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let target = DiffTarget::WorkdirToIndex;
    let operations = [
        ReadOperation::Status {},
        ReadOperation::Diff { target: target.clone() },
        ReadOperation::DiffFiles { target: target.clone(), tracked_only: false },
        ReadOperation::DiffFile { target, path: FIXTURE_FILE.to_owned() },
    ];
    for operation in operations.clone() {
        read(Arc::clone(&scope), &scheduler, path.clone(), operation).await;
    }
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let background_scheduler = scheduler.clone();
    let background = tokio::spawn(async move {
        background_scheduler
            .run(GitOperationKind::BackgroundRead, None, None, move |_| {
                entered.send(()).unwrap();
                waiting.recv().unwrap();
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    let timed = [
        ReadOperation::Status {},
        ReadOperation::DiffFile {
            target: DiffTarget::WorkdirToIndex,
            path: FIXTURE_FILE.to_owned(),
        },
    ];
    let reads = timed.into_iter().map(|operation| {
        let scope = Arc::clone(&scope);
        let scheduler = scheduler.clone();
        let path = path.clone();
        async move {
            let issued_at = Instant::now();
            let result = read(scope, &scheduler, path, operation).await;
            (issued_at.elapsed(), result)
        }
    });
    let results =
        tokio::time::timeout(READ_DEADLINE, futures_util::future::join_all(reads)).await.unwrap();
    release.send(()).unwrap();
    background.await.unwrap().unwrap();
    assert_eq!(results.len(), TIMED_INTERACTIVE_OPERATION_COUNT);
    assert!(matches!(&results[0].1, ReadResult::Status(_)));
    assert!(matches!(&results[1].1, ReadResult::DiffFile(_)));
    for (elapsed, _) in results {
        assert!(elapsed <= INTERACTIVE_READ_BUDGET, "interactive read took {elapsed:?}");
    }
}

#[tokio::test]
async fn read_delayed_in_admission_emits_slow_job_event() {
    if std::env::var_os(SLOW_JOB_TEST_CHILD).is_none() {
        let executable = std::env::current_exe().unwrap();
        let output = std::process::Command::new(executable)
            .arg("read_delayed_in_admission_emits_slow_job_event")
            .arg("--nocapture")
            .env(SLOW_JOB_TEST_CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("slowGitJob"));
        assert!(stderr.contains(SLOW_JOB_QUERY_KEY));
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(workspace_runtime::jobs::SchedulerLimits {
        admitted: 1,
        ..Default::default()
    })
    .unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let holder = tokio::spawn(async move {
        held_scheduler
            .run(GitOperationKind::Read, None, None, move |_| {
                entered.send(()).unwrap();
                waiting.recv().unwrap();
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    let read_scheduler = scheduler.clone();
    let request = tokio::spawn(async move {
        execute_read(
            scope,
            &read_scheduler,
            ReadServices::default(),
            path,
            ReadOperation::Status {},
            Some(JobId { query_key: SLOW_JOB_QUERY_KEY.to_owned(), sequence: 1 }),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while scheduler.submitted_job_count() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(INTERACTIVE_READ_BUDGET + INTERACTIVE_READ_BUDGET).await;
    release.send(()).unwrap();
    holder.await.unwrap().unwrap();
    assert!(matches!(request.await.unwrap().unwrap(), ReadResult::Status(_)));
}

#[tokio::test]
async fn aborting_first_deduplicated_waiter_preserves_second_result() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let mut holders = Vec::new();
    let mut releases = Vec::new();
    for _ in 0..scheduler.interactive_read_capacity() {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, waiting) = mpsc::channel();
        let held = scheduler.clone();
        holders.push(tokio::spawn(async move {
            held.run(GitOperationKind::Read, None, None, move |_| {
                entered.send(()).unwrap();
                waiting.recv().unwrap();
                Ok(())
            })
            .await
        }));
        releases.push(release);
        started.await.unwrap();
    }
    let first_scope = Arc::clone(&scope);
    let first_path = path.clone();
    let first_scheduler = scheduler.clone();
    let first = tokio::spawn(async move {
        read(first_scope, &first_scheduler, first_path, ReadOperation::Status {}).await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while scheduler.submitted_job_count() == holders.len() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut second =
        Box::pin(read(Arc::clone(&scope), &scheduler, path.clone(), ReadOperation::Status {}));
    std::future::poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    first.abort();
    first.await.unwrap_err();
    for release in releases {
        release.send(()).unwrap();
    }
    for holder in holders {
        holder.await.unwrap().unwrap();
    }
    let result = tokio::time::timeout(READ_DEADLINE, second).await.unwrap();
    assert!(matches!(result, ReadResult::Status(_)));
}

#[tokio::test]
async fn cancelling_every_deduplicated_waiter_allows_a_new_read() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let mut holders = Vec::new();
    let mut releases = Vec::new();
    for _ in 0..scheduler.interactive_read_capacity() {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, waiting) = mpsc::channel();
        let held = scheduler.clone();
        holders.push(tokio::spawn(async move {
            held.run(GitOperationKind::Read, None, None, move |_| {
                entered.send(()).unwrap();
                waiting.recv().unwrap();
                Ok(())
            })
            .await
        }));
        releases.push(release);
        started.await.unwrap();
    }
    let first_scope = Arc::clone(&scope);
    let first_path = path.clone();
    let first_scheduler = scheduler.clone();
    let first = tokio::spawn(async move {
        read(first_scope, &first_scheduler, first_path, ReadOperation::Status {}).await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while scheduler.submitted_job_count() == holders.len() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut second =
        Box::pin(read(Arc::clone(&scope), &scheduler, path.clone(), ReadOperation::Status {}));
    std::future::poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    first.abort();
    first.await.unwrap_err();
    drop(second);
    for release in releases {
        release.send(()).unwrap();
    }
    for holder in holders {
        holder.await.unwrap().unwrap();
    }
    tokio::time::timeout(READ_DEADLINE, async {
        while scheduler.admitted_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(scheduler.submitted_job_count(), scheduler.interactive_read_capacity() + 1);
    let next = tokio::time::timeout(
        READ_DEADLINE,
        read(scope, &scheduler, path, ReadOperation::Status {}),
    )
    .await
    .unwrap();
    assert!(matches!(next, ReadResult::Status(_)));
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
    assert_eq!(scheduler.submitted_job_count(), 4);
    first.await.unwrap();
}

#[tokio::test]
async fn identical_read_issued_after_execution_starts_runs_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    std::fs::write(path.join(FIXTURE_FILE), vec![b'x'; EXECUTING_DIFF_BYTES]).unwrap();
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let first_id = JobId { query_key: "executing-shared-read".to_owned(), sequence: 1 };
    let second_id = JobId { query_key: "executing-shared-read".to_owned(), sequence: 2 };
    let first = {
        let scope = Arc::clone(&scope);
        let scheduler = scheduler.clone();
        let path = path.clone();
        let job = first_id.clone();
        tokio::spawn(async move {
            read_with_job(
                scope,
                &scheduler,
                path,
                ReadOperation::DiffFiles {
                    target: DiffTarget::WorkdirToIndex,
                    tracked_only: false,
                },
                job,
            )
            .await
        })
    };
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&first_id), Ok(progress) if progress.phase == JobPhase::Running) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!first.is_finished());
    tokio::time::sleep(EXECUTION_START_SETTLE).await;
    let second = read_with_job(
        scope,
        &scheduler,
        path,
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
        second_id.clone(),
    )
    .await;
    assert!(matches!(second, ReadResult::DiffFiles(_)));
    assert!(matches!(first.await.unwrap(), ReadResult::DiffFiles(_)));
    assert_eq!(scheduler.submitted_job_count(), 4);
    assert_eq!(scheduler.poll(&second_id).unwrap().phase, JobPhase::Succeeded);
}

#[tokio::test]
async fn newer_refresh_supersedes_queued_work_for_the_same_query() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use shared_errors::Error;
    use shared_types::{JobId, JobPhase};

    let scheduler = GitScheduler::new(Default::default()).unwrap();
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
