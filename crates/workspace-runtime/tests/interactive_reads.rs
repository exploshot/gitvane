use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use shared_types::DiffTarget;
use shared_types::{GraphPageRequest, JobCancelRequest, JobCancellationReason, JobId, JobPhase};
use workspace_runtime::jobs::{
    GitOperationKind, GitScheduler, INTERACTIVE_READ_BUDGET, SchedulerLimits,
};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const REMOTE_COUNT: usize = 53;
const BRANCH_COUNT: usize = 64;
const TRACKED_FILE_COUNT: usize = 5_000;
const NESTED_DIRECTORY_COUNT: usize = 50;
const FIXTURE_FILE: &str = "dirty.txt";
const SECOND_DIRTY_FILE: &str = "nested-0/tracked-0.txt";
const ADDED_FILE: &str = "added.txt";
const REMOTE_URL: &str = "https://example.test/fixture";
const READ_DEADLINE: Duration = Duration::from_secs(10);
const EXECUTING_DIFF_BYTES: usize = 64 * 1024 * 1024;
const TIMED_INTERACTIVE_OPERATION_COUNT: usize = 2;
const FULL_DIFF_QUERY_KEY: &str = "background-full-diff";
const DIFF_FILES_QUERY_KEY: &str = "background-diff-files";
const DIFF_STATS_QUERY_KEY: &str = "background-diff-stats";
const WORKTREE_WIP_QUERY_KEY: &str = "background-worktree-wip";
const WORKTREE_WIP_TARGET_REF: &str = "HEAD";
const MIN_DIFF_FILES: usize = 2;
const SLOW_JOB_TEST_CHILD: &str = "GITVANE_SLOW_ADMISSION_TEST_CHILD";
const SLOW_JOB_QUERY_KEY: &str = "admission-slow-status";
const BACKGROUND_REGISTRY_RECORDS: usize = 4;
const BACKGROUND_HOLD_DEADLINE: Duration = Duration::from_secs(30);
const HISTORY_PAGE_LIMIT: u32 = 1;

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
async fn identical_interactive_refreshes_run_independently() {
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
    assert_eq!(scheduler.submitted_job_count(), 3);
}

#[tokio::test]
async fn cancelled_public_job_waiting_for_admission_never_reads_repository() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler =
        GitScheduler::new(SchedulerLimits { admitted: 1, records: 2, result_bytes: 1024 }).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Read,
                None,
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
    let job = JobId { query_key: "cancel-during-admission".to_owned(), sequence: 1 };
    let pending_scheduler = scheduler.clone();
    let pending_job = job.clone();
    let pending = tokio::spawn(async move {
        execute_read(
            scope,
            &pending_scheduler,
            ReadServices::default(),
            path.join("missing"),
            ReadOperation::Status {},
            Some(pending_job),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&job), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let cancelled = scheduler
        .cancel(&JobCancelRequest {
            job: job.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .unwrap();
    assert!(matches!(cancelled.phase, JobPhase::Cancelled { .. }));
    assert!(matches!(pending.await.unwrap(), Err(shared_errors::Error::JobCancelled { .. })));
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
}

#[tokio::test]
async fn interactive_status_and_diff_reads_meet_budget_with_saturated_background_lane() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    std::fs::write(path.join(SECOND_DIRTY_FILE), "changed\n").unwrap();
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
        tokio::time::timeout(
            READ_DEADLINE,
            read(Arc::clone(&scope), &scheduler, path.clone(), operation),
        )
        .await
        .unwrap();
    }
    let background_capacity = scheduler.background_read_capacity();
    assert!(background_capacity > 0);
    let mut background = Vec::new();
    let mut releases = Vec::new();
    for index in 0..background_capacity {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, waiting) = tokio::sync::oneshot::channel();
        let background_scheduler = scheduler.clone();
        background.push(tokio::spawn(async move {
            background_scheduler
                .run_background_async(
                    workspace_runtime::jobs::named_job(&format!("test-scheduler-job-{index}"))
                        .expect("test job"),
                    move |_| async move {
                        entered.send(()).unwrap();
                        waiting.await.unwrap();
                        Ok(index)
                    },
                )
                .await
        }));
        releases.push(release);
        tokio::time::timeout(READ_DEADLINE, started).await.unwrap().unwrap();
    }
    let backlog_job = JobId { query_key: "background-backlog".to_owned(), sequence: 1 };
    let background_scheduler = scheduler.clone();
    let backlog_id = backlog_job.clone();
    let backlog = tokio::spawn(async move {
        background_scheduler
            .run(GitOperationKind::BackgroundRead, None, Some(backlog_id), |_| Ok(()))
            .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&backlog_job), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let full_diff_job = JobId { query_key: FULL_DIFF_QUERY_KEY.to_owned(), sequence: 1 };
    let full_diff_scope = Arc::clone(&scope);
    let full_diff_scheduler = scheduler.clone();
    let full_diff_path = path.clone();
    let full_diff_id = full_diff_job.clone();
    let full_diff = tokio::spawn(async move {
        read_with_job(
            full_diff_scope,
            &full_diff_scheduler,
            full_diff_path,
            ReadOperation::Diff { target: DiffTarget::WorkdirToIndex },
            full_diff_id,
        )
        .await
    });
    tokio::time::timeout(READ_DEADLINE, async {
        while !matches!(scheduler.poll(&full_diff_job), Ok(progress) if progress.phase == JobPhase::Queued) {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let queued_diff_operations = [
        (
            JobId { query_key: DIFF_STATS_QUERY_KEY.to_owned(), sequence: 1 },
            ReadOperation::DiffStats {
                target: DiffTarget::WorkdirToIndex,
                paths: Vec::new(),
                tracked_only: false,
            },
        ),
        (
            JobId { query_key: WORKTREE_WIP_QUERY_KEY.to_owned(), sequence: 1 },
            ReadOperation::WorktreeWipDiff { target_ref: WORKTREE_WIP_TARGET_REF.to_owned() },
        ),
    ];
    let mut queued_diff_reads = Vec::new();
    for (id, operation) in queued_diff_operations {
        let read_scope = Arc::clone(&scope);
        let read_scheduler = scheduler.clone();
        let read_path = path.clone();
        let queued_id = id.clone();
        queued_diff_reads.push(tokio::spawn(async move {
            read_with_job(read_scope, &read_scheduler, read_path, operation, queued_id).await
        }));
        tokio::time::timeout(READ_DEADLINE, async {
            while !matches!(scheduler.poll(&id), Ok(progress) if progress.phase == JobPhase::Queued)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    let listing_job = JobId { query_key: DIFF_FILES_QUERY_KEY.to_owned(), sequence: 1 };
    let listing = tokio::time::timeout(
        READ_DEADLINE,
        read_with_job(
            Arc::clone(&scope),
            &scheduler,
            path.clone(),
            ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
            listing_job.clone(),
        ),
    )
    .await
    .unwrap();
    assert!(matches!(listing, ReadResult::DiffFiles(files) if files.len() >= MIN_DIFF_FILES));
    let listing_progress = scheduler.poll(&listing_job).unwrap();
    assert_eq!(listing_progress.phase, JobPhase::Succeeded);
    assert!(listing_progress.completed_units as usize >= MIN_DIFF_FILES);
    assert_eq!(listing_progress.total_units, Some(listing_progress.completed_units));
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
    assert_eq!(results.len(), TIMED_INTERACTIVE_OPERATION_COUNT);
    assert!(matches!(&results[0].1, ReadResult::Status(_)));
    assert!(matches!(&results[1].1, ReadResult::DiffFile(_)));
    for (elapsed, _) in results {
        assert!(elapsed <= INTERACTIVE_READ_BUDGET, "interactive read took {elapsed:?}");
    }
    std::fs::write(path.join(ADDED_FILE), "added\n").unwrap();
    let issued_at = Instant::now();
    let added = tokio::time::timeout(
        READ_DEADLINE,
        read(
            Arc::clone(&scope),
            &scheduler,
            path.clone(),
            ReadOperation::DiffFile {
                target: DiffTarget::WorkdirToIndex,
                path: ADDED_FILE.to_owned(),
            },
        ),
    )
    .await
    .unwrap();
    let added_elapsed = issued_at.elapsed();
    assert!(matches!(added, ReadResult::DiffFile(_)));
    assert!(added_elapsed <= INTERACTIVE_READ_BUDGET, "added-file diff took {added_elapsed:?}");
    std::fs::remove_file(path.join(FIXTURE_FILE)).unwrap();
    let issued_at = Instant::now();
    let deleted = tokio::time::timeout(
        READ_DEADLINE,
        read(
            Arc::clone(&scope),
            &scheduler,
            path.clone(),
            ReadOperation::DiffFile {
                target: DiffTarget::WorkdirToIndex,
                path: FIXTURE_FILE.to_owned(),
            },
        ),
    )
    .await
    .unwrap();
    let deleted_elapsed = issued_at.elapsed();
    assert!(matches!(deleted, ReadResult::DiffFile(_)));
    assert!(
        deleted_elapsed <= INTERACTIVE_READ_BUDGET,
        "deleted-file diff took {deleted_elapsed:?}"
    );
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held_path = path.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Read,
                Some(held_path),
                Some(workspace_runtime::jobs::named_job("held-status-read").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(BACKGROUND_HOLD_DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(READ_DEADLINE, started).await.unwrap().unwrap();
    let file = tokio::time::timeout(
        READ_DEADLINE,
        read(
            scope,
            &scheduler,
            path,
            ReadOperation::DiffFile {
                target: DiffTarget::WorkdirToIndex,
                path: SECOND_DIRTY_FILE.to_owned(),
            },
        ),
    )
    .await
    .unwrap();
    assert!(matches!(file, ReadResult::DiffFile(_)));
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    for release in releases {
        release.send(()).unwrap();
    }
    for held in background {
        tokio::time::timeout(BACKGROUND_HOLD_DEADLINE, held).await.unwrap().unwrap().unwrap();
    }
    tokio::time::timeout(BACKGROUND_HOLD_DEADLINE, backlog).await.unwrap().unwrap().unwrap();
    let full_files =
        match tokio::time::timeout(BACKGROUND_HOLD_DEADLINE, full_diff).await.unwrap().unwrap() {
            ReadResult::Diff(files) => files,
            _ => panic!("expected full diff"),
        };
    assert!(full_files.len() >= MIN_DIFF_FILES);
    let progress = scheduler.poll(&full_diff_job).unwrap();
    assert_eq!(progress.phase, JobPhase::Succeeded);
    assert_eq!(progress.completed_units as usize, full_files.len());
    assert_eq!(progress.total_units, Some(progress.completed_units));
    assert!(matches!(
        tokio::time::timeout(BACKGROUND_HOLD_DEADLINE, queued_diff_reads.remove(0))
            .await
            .unwrap()
            .unwrap(),
        ReadResult::DiffStats(_)
    ));
    let wip_files =
        match tokio::time::timeout(BACKGROUND_HOLD_DEADLINE, queued_diff_reads.remove(0))
            .await
            .unwrap()
            .unwrap()
        {
            ReadResult::Diff(files) => files,
            _ => panic!("expected WIP diff"),
        };
    assert!(wip_files.len() >= MIN_DIFF_FILES);
    let wip_progress = scheduler
        .poll(&JobId { query_key: WORKTREE_WIP_QUERY_KEY.to_owned(), sequence: 1 })
        .unwrap();
    assert_eq!(wip_progress.phase, JobPhase::Succeeded);
    assert!(wip_progress.completed_units as usize > wip_files.len());
    assert_eq!(wip_progress.total_units, Some(wip_progress.completed_units));
}

#[tokio::test]
async fn full_background_registry_does_not_block_file_list_or_history_pages() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: 1,
        records: BACKGROUND_REGISTRY_RECORDS,
        result_bytes: SchedulerLimits::default().result_bytes,
    })
    .unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::BackgroundRead,
                None,
                Some(JobId { query_key: "registry-holder".to_owned(), sequence: 1 }),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(BACKGROUND_HOLD_DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    started.await.unwrap();
    let mut backlog = Vec::new();
    for index in 0..BACKGROUND_REGISTRY_RECORDS - 1 {
        let id = JobId { query_key: format!("registry-backlog-{index}"), sequence: 1 };
        let queued = scheduler.clone();
        let submitted = id.clone();
        backlog.push(tokio::spawn(async move {
            queued.run(GitOperationKind::BackgroundRead, None, Some(submitted), |_| Ok(())).await
        }));
        tokio::time::timeout(READ_DEADLINE, async {
            while !matches!(scheduler.poll(&id), Ok(progress) if progress.phase == JobPhase::Queued)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(backlog.len() + 1, BACKGROUND_REGISTRY_RECORDS);
    assert_eq!(scheduler.submitted_job_count(), BACKGROUND_REGISTRY_RECORDS);
    let files = tokio::time::timeout(
        READ_DEADLINE,
        read(
            Arc::clone(&scope),
            &scheduler,
            path.clone(),
            ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
        ),
    )
    .await
    .unwrap();
    assert!(matches!(files, ReadResult::DiffFiles(files) if !files.is_empty()));
    let pages = git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default()).unwrap();
    let services =
        ReadServices { graph_pages: Some(Arc::new(Mutex::new(pages))), ..ReadServices::default() };
    let request = || GraphPageRequest {
        pinned_sha: None,
        seed_filter: None,
        cursor: None,
        limit: HISTORY_PAGE_LIMIT,
    };
    let graph = tokio::time::timeout(
        READ_DEADLINE,
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            ReadOperation::GraphPage { request: request() },
            Some(JobId { query_key: "indexed-page".to_owned(), sequence: 1 }),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(graph, ReadResult::GraphPage(_)));
    let revision =
        git2::Repository::open(&path).unwrap().head().unwrap().peel_to_commit().unwrap().id();
    let log = tokio::time::timeout(
        READ_DEADLINE,
        execute_read(
            scope,
            &scheduler,
            services,
            path,
            ReadOperation::LogPage {
                request: request(),
                positive_refs: vec![revision.to_string()],
                filter: git_engine::LogFilter::default(),
                graph: false,
                oneline: true,
                cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
            },
            Some(JobId { query_key: "indexed-log-page".to_owned(), sequence: 1 }),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(log, ReadResult::LogPage { .. }));
    assert!(!held.is_finished());
    assert!(backlog.iter().all(|job| !job.is_finished()));
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    for job in backlog {
        job.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn read_delayed_in_admission_keeps_scheduler_telemetry_off_stderr() {
    if std::env::var_os(SLOW_JOB_TEST_CHILD).is_none() {
        let executable = std::env::current_exe().unwrap();
        let output = std::process::Command::new(executable)
            .arg("read_delayed_in_admission_keeps_scheduler_telemetry_off_stderr")
            .arg("--nocapture")
            .env(SLOW_JOB_TEST_CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("slowGitJob"));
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
            .run(
                GitOperationKind::Read,
                None,
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv().unwrap();
                    Ok(())
                },
            )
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
    assert_eq!(scheduler.submitted_job_count(), 2);
    first.await.unwrap();
}
