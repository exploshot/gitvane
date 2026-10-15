use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use shared_types::{GraphPageRequest, JobId, JobPhase};
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, JobLane, SchedulerLimits};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const DEADLINE: Duration = Duration::from_secs(10);
const EXPECTED_LONG_READS: usize = 3;
const EXPECTED_QUEUED_READS: usize = 2;
const MINIMUM_WORK_UNITS: u32 = 1;
const ADMITTED_JOBS: usize = 2;
const RECORDED_JOBS: usize = 4;
const PAGE_LIMIT: u32 = 1;
const FIXTURE_FILE: &str = "file.txt";
const FIXTURE_CONTENT: &str = "one line\n";

fn fixture(path: &Path) -> String {
    let repository = git2::Repository::init(path).unwrap();
    std::fs::write(path.join(FIXTURE_FILE), FIXTURE_CONTENT).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(FIXTURE_FILE)).unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .unwrap()
        .to_string()
}

fn scope(path: &Path) -> Arc<RepositoryScope> {
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(path).unwrap();
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    scope
}

fn page_request() -> GraphPageRequest {
    GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: PAGE_LIMIT }
}

fn long_reads(revision: &str) -> Vec<ReadOperation> {
    vec![
        ReadOperation::FileBlame { path: FIXTURE_FILE.to_owned(), revision: None },
        ReadOperation::GraphPage { request: page_request() },
        ReadOperation::LogPage {
            request: page_request(),
            positive_refs: vec![revision.to_owned()],
            filter: git_engine::LogFilter::default(),
            graph: false,
            oneline: true,
            cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
        },
    ]
}

fn assert_long_read_population(operations: &[ReadOperation]) {
    assert_eq!(operations.len(), EXPECTED_LONG_READS);
    assert!(
        operations.iter().any(|operation| matches!(operation, ReadOperation::FileBlame { .. }))
    );
    assert!(
        operations.iter().any(|operation| matches!(operation, ReadOperation::GraphPage { .. }))
    );
    assert!(operations.iter().any(|operation| matches!(operation, ReadOperation::LogPage { .. })));
}

fn job(index: usize) -> JobId {
    JobId { query_key: format!("long-read-{index}"), sequence: 1 }
}

#[tokio::test]
async fn saturated_long_reads_do_not_queue_repository_status() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let revision = fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: ADMITTED_JOBS,
        records: RECORDED_JOBS,
        ..SchedulerLimits::default()
    })
    .unwrap();
    let operations = long_reads(&revision);
    assert_long_read_population(&operations);
    let population = operations.len();
    let (entered_sender, mut entered_receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut releases = Vec::new();
    let mut handles = Vec::new();
    for (index, _) in operations.into_iter().enumerate() {
        let (release_sender, release_receiver) = mpsc::channel();
        releases.push(release_sender);
        let entered = entered_sender.clone();
        let scheduler = scheduler.clone();
        let repository = path.clone();
        handles.push(tokio::spawn(async move {
            scheduler
                .run_read_in_lane(
                    GitOperationKind::HeavyRead,
                    JobLane::Background,
                    Some(repository),
                    Some(job(index)),
                    move |context| {
                        context.report(0, None)?;
                        entered.send(index).unwrap();
                        release_receiver.recv_timeout(DEADLINE * 3).unwrap();
                        context.report(1, Some(1))?;
                        Ok(())
                    },
                )
                .await
        }));
        if index == 0 {
            tokio::time::timeout(DEADLINE, entered_receiver.recv()).await.unwrap().unwrap();
        }
    }
    tokio::time::timeout(DEADLINE, async {
        loop {
            let progress =
                (0..population).map(|index| scheduler.poll(&job(index))).collect::<Vec<_>>();
            if progress.iter().all(Result::is_ok) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let progress =
        (0..population).map(|index| scheduler.poll(&job(index)).unwrap()).collect::<Vec<_>>();
    assert_eq!(progress.len(), EXPECTED_LONG_READS);
    let running = progress.iter().filter(|item| item.phase == JobPhase::Running).count();
    let queued = progress.iter().filter(|item| item.phase == JobPhase::Queued).count();
    assert_eq!(running, 1);
    assert_eq!(queued, EXPECTED_QUEUED_READS);
    let status = tokio::time::timeout(
        DEADLINE,
        execute_read(
            scope,
            &scheduler,
            ReadServices::default(),
            path,
            ReadOperation::Status {},
            Some(JobId { query_key: "independent-status".to_owned(), sequence: 1 }),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    )
    .await;
    for release in releases {
        release.send(()).unwrap();
    }
    for handle in handles {
        handle.await.unwrap().unwrap();
    }
    assert!(matches!(status.unwrap().unwrap(), ReadResult::Status(_)));
}

#[tokio::test]
async fn long_reads_publish_work_progress_in_scheduler_records() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let revision = fixture(&path);
    let scope = scope(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let pages = git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default()).unwrap();
    let services =
        ReadServices { graph_pages: Some(Arc::new(Mutex::new(pages))), ..ReadServices::default() };
    let operations = long_reads(&revision);
    assert_long_read_population(&operations);
    let mut counts = Vec::new();
    for (index, operation) in operations.into_iter().enumerate() {
        let expected = match &operation {
            ReadOperation::FileBlame { .. } => JobLane::Background,
            ReadOperation::GraphPage { .. } | ReadOperation::LogPage { .. } => JobLane::Interactive,
            _ => panic!("unexpected long read operation"),
        };
        assert_eq!(operation.lane(), expected);
        let result = execute_read(
            Arc::clone(&scope),
            &scheduler,
            services.clone(),
            path.clone(),
            operation,
            Some(job(index)),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap();
        let units = match result {
            ReadResult::FileBlame(blame) => blame.lines.len(),
            ReadResult::GraphPage(page) | ReadResult::LogPage { page, .. } => page.nodes.len(),
            _ => panic!("unexpected long read result"),
        };
        counts.push(units);
        let progress = scheduler.poll(&job(index)).unwrap();
        assert_eq!(progress.phase, JobPhase::Succeeded);
        assert!(progress.completed_units >= MINIMUM_WORK_UNITS);
        assert_eq!(progress.total_units, Some(progress.completed_units));
    }
    assert_eq!(counts.len(), EXPECTED_LONG_READS);
    assert_eq!(counts, vec![1; EXPECTED_LONG_READS]);
}
