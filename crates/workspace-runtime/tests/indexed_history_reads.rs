use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use shared_errors::{Error, HistoryIndexRetry, Result};
use shared_types::HistoryIndexStatus;
use shared_types::provider::ProviderKind;
use shared_types::repository_insights::OwnershipGaps;
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::history_index::{HistoryIndexService, HistoryOwner};
use workspace_runtime::history_reveal::{
    REVEAL_WINDOW_ROWS, RevealOutcome, open_index, reveal_window,
};
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read, execute_read,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};

const COMMITS: usize = 12;
const REVEAL_BUDGET_AT_10_000_COMMITS: Duration = Duration::from_millis(10);
const REVEAL_BUDGET_AT_100_000_COMMITS: Duration = Duration::from_millis(20);
const REVEAL_LATENCY_BUDGETS: [(usize, Duration); 2] = [
    (10_000, REVEAL_BUDGET_AT_10_000_COMMITS),
    // see NGG-2570
    (100_000, REVEAL_BUDGET_AT_100_000_COMMITS),
];
const INDEX_SETTLE: Duration = Duration::from_secs(300);
const REVEAL_LATENCY_SAMPLES: usize = 9;
const LARGE_BASE_TIMESTAMP: u64 = 1_500_000_000;
const SETTLE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);
const ABSENT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const OWNER_A: &str = "session-aaaaaaaaaaaa:incarnation-aaaaaaaa:grant-aaaaaaaaaaaaa";
const OWNER_A_PREFIX: &str = "session-aaaaaaaaaaaa:incarnation-aaaaaaaa:grant-aaaaaaaaaaaaaa";
const OWNER_B: &str = "session-bbbbbbbbbbbb:incarnation-bbbbbbbb:grant-bbbbbbbbbbbbb";
const SCOPE_A: &str = "session-aaaaaaaaaaaa:";
const LARGE_MESSAGE_BYTES: usize = 900 * 1024;
const LARGE_HISTORY_NODES: usize = 150;
const OLD_LAYOUT_CAP_BYTES: usize = 128 * 1024 * 1024;
const PAUSED_INDEX_BATCH: usize = 256;
const PAUSED_HISTORY_COMMITS: usize = PAUSED_INDEX_BATCH + 1;
const HEAD_FILE: &str = "HEAD";
const HOTSPOT_ANALYSIS_CHECKPOINT: usize = 1;

#[tokio::test]
async fn history_index_refuses_a_repository_that_no_longer_opens() {
    let fixture = Fixture::build();
    let admission = fixture.admission();
    let authority = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        admission,
        HistoryOwner::in_process(),
    )
    .unwrap();
    std::fs::remove_file(fixture.path.join(".git").join(HEAD_FILE)).unwrap();
    let result = fixture.history().start_admitted_history(
        fixture.path.to_str().unwrap().to_owned(),
        None,
        authority.clone(),
        false,
    );
    assert!(matches!(result, Err(Error::RepositoryPathUnavailable { .. })));
    std::fs::remove_dir_all(fixture.path.join(".git")).expect("remove Git metadata");
    let result = fixture
        .history()
        .current_ownership_gaps(
            fixture.path.to_str().expect("UTF-8 repository path"),
            &authority,
            0,
            Some(ProviderKind::GitHub),
            &|| Ok(()),
        )
        .expect("typed ownership result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
}

fn git(path: &Path, arguments: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(arguments).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn revision_shas(path: &Path) -> BTreeSet<String> {
    let output =
        Command::new("git").arg("-C").arg(path).args(["rev-list", "HEAD"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let shas: BTreeSet<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(shas.len(), COMMITS, "the fixture must contain exactly {COMMITS} commits");
    shas
}

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    db: Arc<store::StoreHandle>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    services: ReadServices,
    events: Arc<Mutex<Vec<String>>>,
    pause_requested: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    resume: Arc<AtomicBool>,
}

impl Fixture {
    fn build() -> Self {
        Self::assemble(|path| {
            for index in 0..COMMITS {
                git(path, &["commit", "--allow-empty", "-m", &format!("commit {index}")]);
            }
        })
    }

    fn build_large(commits: usize) -> Self {
        Self::assemble(|path| {
            let mut stream = String::new();
            for index in 0..commits {
                let message = format!("commit {index}");
                stream.push_str(&format!(
                    "commit refs/heads/main\ncommitter Indexed <indexed@example.test> {} +0000\ndata {}\n{message}\n\n",
                    LARGE_BASE_TIMESTAMP + index as u64,
                    message.len()
                ));
            }
            let mut importer = Command::new("git")
                .arg("-C")
                .arg(path)
                .args(["fast-import", "--quiet"])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            importer.stdin.take().unwrap().write_all(stream.as_bytes()).unwrap();
            assert!(importer.wait().unwrap().success());
            git(path, &["reset", "--hard", "main"]);
        })
    }

    fn assemble(populate: impl FnOnce(&Path)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        git(&path, &["init", "-b", "main"]);
        git(&path, &["config", "user.name", "Indexed fixture"]);
        git(&path, &["config", "user.email", "indexed@example.test"]);
        populate(&path);
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&path).unwrap(),
                &path,
                GrantSource::UserDialog,
            )
            .unwrap();
        let scheduler = GitScheduler::new(Default::default()).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let pause_requested = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let resume = Arc::new(AtomicBool::new(false));
        let callback_pause = Arc::clone(&pause_requested);
        let callback_paused = Arc::clone(&paused);
        let callback_resume = Arc::clone(&resume);
        let db = Arc::new(store::open_in_memory().unwrap());
        let history = Arc::new(HistoryIndexService::new(
            Arc::clone(&db),
            Arc::clone(&scope),
            scheduler.clone(),
            tokio::runtime::Handle::current(),
            Arc::new(move |progress: workspace_runtime::history_index::IndexProgress| {
                sink.lock().unwrap().push(progress.snapshot);
                if callback_pause.load(Ordering::Acquire)
                    && progress.indexed_count == PAUSED_INDEX_BATCH as u64
                    && !progress.is_complete
                {
                    callback_paused.store(true, Ordering::Release);
                    while !callback_resume.load(Ordering::Acquire) {
                        std::thread::sleep(POLL);
                    }
                }
                Ok(())
            }),
        ));
        let services = ReadServices {
            remote_credentials: None,
            graph_cache: None,
            graph_pages: None,
            history_index: Some(history),
            review_store: None,
        };
        Self {
            _root: root,
            path,
            db,
            scope,
            scheduler,
            services,
            events,
            pause_requested,
            paused,
            resume,
        }
    }

    async fn read(&self, operation: ReadOperation) -> Result<workspace_runtime::reads::ReadResult> {
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.services.clone(),
            self.path.clone(),
            operation,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    }

    fn admission(&self) -> Arc<RepositoryAdmission> {
        Arc::new(self.scope.admit(&self.path).unwrap())
    }

    async fn owned_read(
        &self,
        owner: &str,
        operation: ReadOperation,
    ) -> Result<workspace_runtime::reads::ReadResult> {
        execute_admitted_read(
            ReadAuthority::new(
                Arc::clone(&self.scope),
                self.admission(),
                HistoryOwner::new(owner.to_owned()).unwrap(),
            ),
            &self.scheduler,
            self.services.clone(),
            operation,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .await
    }

    fn history(&self) -> Arc<HistoryIndexService> {
        Arc::clone(self.services.history_index.as_ref().unwrap())
    }
}

struct ResumeOnDrop(Arc<AtomicBool>);

#[tokio::test]
async fn indexed_status_keeps_refs_on_the_row_snapshot_after_an_external_commit() {
    let fixture = Fixture::build();
    let old = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert_eq!(old.refs.len(), 1);
    assert!(old.refs[0].is_head);
    let old_head = old.refs[0].target_sha.clone();
    let complete = local_completed(&fixture, &old.snapshot).await;
    assert_eq!(complete.indexed_count, COMMITS as u64);
    git(&fixture.path, &["commit", "--allow-empty", "-m", "external"]);
    let progress = fixture
        .read(ReadOperation::CommitIndexProgress { snapshot: old.snapshot.clone() })
        .await
        .unwrap()
        .into_commit_index_progress()
        .unwrap();
    assert_eq!(progress.refs.len(), 1);
    assert_eq!(progress.refs[0].target_sha, old_head);
    let new = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert_eq!(new.refs.len(), 1);
    assert_ne!(new.refs[0].target_sha, old_head);
    assert!(new.refs[0].is_head);
}

#[tokio::test]
async fn indexed_hotspots_return_scoped_empty_result_for_commits_without_file_changes() {
    let fixture = Fixture::build();
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    let status = local_completed(&fixture, &started.snapshot).await;
    assert_eq!(status.indexed_count, COMMITS as u64);
    let result = fixture
        .read(ReadOperation::FileHotspots { snapshot: started.snapshot, since: 0 })
        .await
        .unwrap()
        .into_file_hotspots()
        .unwrap();
    let FileHotspots::Available { files, .. } = result else { panic!("hotspots unavailable") };
    assert!(files.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_hotspots_report_building_until_history_completes() {
    let fixture = Fixture::build();
    for index in COMMITS..PAUSED_HISTORY_COMMITS {
        git(&fixture.path, &["commit", "--allow-empty", "-m", &format!("commit {index}")]);
    }
    let release = ResumeOnDrop(Arc::clone(&fixture.resume));
    fixture.pause_requested.store(true, Ordering::Release);
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("started index")
        .into_commit_index_status()
        .expect("index status");
    let deadline = Instant::now() + SETTLE;
    while !fixture.paused.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "index did not pause");
        tokio::time::sleep(POLL).await;
    }
    let building = fixture
        .read(ReadOperation::FileHotspots { snapshot: started.snapshot.clone(), since: 0 })
        .await
        .expect("building read")
        .into_file_hotspots()
        .expect("hotspot state");
    assert_eq!(building, FileHotspots::IndexBuilding);
    drop(release);
    let status = local_completed(&fixture, &started.snapshot).await;
    assert!(status.is_complete);
    let ready = fixture
        .read(ReadOperation::FileHotspots { snapshot: started.snapshot, since: 0 })
        .await
        .expect("completed read")
        .into_file_hotspots()
        .expect("hotspot state");
    assert!(matches!(ready, FileHotspots::Available { .. }));
}

async fn pause_index_worker(fixture: &Fixture, owner: &str) {
    for index in COMMITS..PAUSED_HISTORY_COMMITS {
        git(&fixture.path, &["commit", "--allow-empty", "-m", &format!("commit {index}")]);
    }
    fixture.pause_requested.store(true, Ordering::Release);
    fixture
        .owned_read(
            owner,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .expect("start paused index");
    let deadline = Instant::now() + SETTLE;
    while !fixture.paused.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "index did not pause");
        tokio::time::sleep(POLL).await;
    }
}

async fn current_hotspots_ready(fixture: &Fixture, owner: &str) -> FileHotspots {
    let deadline = Instant::now() + SETTLE;
    loop {
        let result = fixture
            .owned_read(owner, ReadOperation::CurrentFileHotspots { since: 0 })
            .await
            .expect("current hotspot read")
            .into_file_hotspots()
            .expect("hotspot state");
        if matches!(&result, FileHotspots::Available { .. }) {
            return result;
        }
        assert!(
            matches!(&result, FileHotspots::IndexBuilding | FileHotspots::SnapshotReplaced),
            "current hotspot read became unavailable"
        );
        assert!(Instant::now() < deadline, "current hotspot read never completed");
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn current_hotspots_report_replaced_snapshot_while_previous_worker_stops() {
    let fixture = Fixture::build();
    let release = ResumeOnDrop(Arc::clone(&fixture.resume));
    pause_index_worker(&fixture, OWNER_A).await;
    git(&fixture.path, &["commit", "--allow-empty", "-m", "replacement"]);

    let transient = fixture
        .owned_read(OWNER_A, ReadOperation::CurrentFileHotspots { since: 0 })
        .await
        .expect("replacement is a typed read")
        .into_file_hotspots()
        .expect("hotspot state");
    assert_eq!(transient, FileHotspots::SnapshotReplaced);

    drop(release);
    assert!(matches!(
        current_hotspots_ready(&fixture, OWNER_A).await,
        FileHotspots::Available { .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn current_hotspots_report_building_while_another_owner_uses_the_index_worker() {
    let fixture = Fixture::build();
    let release = ResumeOnDrop(Arc::clone(&fixture.resume));
    pause_index_worker(&fixture, OWNER_A).await;

    let transient = fixture
        .owned_read(OWNER_B, ReadOperation::CurrentFileHotspots { since: 0 })
        .await
        .expect("busy worker is a typed read")
        .into_file_hotspots()
        .expect("hotspot state");
    assert_eq!(transient, FileHotspots::IndexBuilding);

    drop(release);
    assert!(matches!(
        current_hotspots_ready(&fixture, OWNER_B).await,
        FileHotspots::Available { .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_status_waits_for_the_index_worker_then_starts() {
    let fixture = Fixture::build();
    let release = ResumeOnDrop(Arc::clone(&fixture.resume));
    pause_index_worker(&fixture, OWNER_A).await;
    let pending = fixture.owned_read(
        OWNER_B,
        ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
    );
    tokio::pin!(pending);
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut pending).await.is_err());
    drop(release);
    let result = tokio::time::timeout(SETTLE, pending).await.unwrap().unwrap();
    let status = result.into_commit_index_status().unwrap();
    assert!(!status.snapshot.is_empty());
    assert!(matches!(
        owned_completed(&fixture, OWNER_B, &status.snapshot).await,
        HistoryIndexStatus { is_complete: true, .. }
    ));
}

#[tokio::test]
async fn indexed_hotspots_report_replaced_snapshot_then_read_new_history() {
    let fixture = Fixture::build();
    let first = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("first index")
        .into_commit_index_status()
        .expect("first status");
    local_completed(&fixture, &first.snapshot).await;
    git(&fixture.path, &["commit", "--allow-empty", "-m", "replacement"]);
    let replacement = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("replacement index")
        .into_commit_index_status()
        .expect("replacement status");
    assert_ne!(first.snapshot, replacement.snapshot);
    let stale = fixture
        .read(ReadOperation::FileHotspots { snapshot: first.snapshot, since: 0 })
        .await
        .expect("stale read")
        .into_file_hotspots()
        .expect("hotspot state");
    assert_eq!(stale, FileHotspots::SnapshotReplaced);
    local_completed(&fixture, &replacement.snapshot).await;
    let ready = fixture
        .read(ReadOperation::FileHotspots { snapshot: replacement.snapshot, since: 0 })
        .await
        .expect("replacement read")
        .into_file_hotspots()
        .expect("hotspot state");
    assert!(matches!(ready, FileHotspots::Available { .. }));
}

#[tokio::test]
async fn warm_history_job_keeps_layout_validation_reads_outside_the_tip_delta() {
    const MIN_POPULATION: usize = 10;
    const MAX_DELTA_IO: usize = 2;
    let fixture = Fixture::build();
    let initial = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("initial history")
        .into_commit_index_status()
        .expect("initial status");
    let complete = local_completed(&fixture, &initial.snapshot).await;
    assert!(complete.indexed_count as usize >= MIN_POPULATION);
    let completed = Arc::new(AtomicUsize::new(0));
    let completed_callback = Arc::clone(&completed);
    let service = HistoryIndexService::new(
        Arc::clone(&fixture.db),
        Arc::clone(&fixture.scope),
        fixture.scheduler.clone(),
        tokio::runtime::Handle::current(),
        Arc::new(move |progress| {
            if progress.is_complete {
                completed_callback.store(progress.indexed_count as usize, Ordering::Release);
            }
            Ok(())
        }),
    );
    let admission = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        fixture.admission(),
        HistoryOwner::in_process(),
    )
    .expect("history admission");
    let repo = fixture.path.to_str().expect("repository path").to_owned();
    service
        .start_admitted_history(repo.clone(), None, admission.clone(), false)
        .expect("warm history job");
    tokio::time::timeout(SETTLE, async {
        while completed.load(Ordering::Acquire) < complete.indexed_count as usize {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("warm history completion");
    let warm_reads = service.layout_validation_reads_for_test();
    assert!(warm_reads >= complete.indexed_count as usize);
    git(&fixture.path, &["commit", "--allow-empty", "-m", "tip delta"]);
    service.start_admitted_history(repo, None, admission, false).expect("tip history job");
    let expected = complete.indexed_count as usize + 1;
    tokio::time::timeout(SETTLE, async {
        while completed.load(Ordering::Acquire) < expected {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("tip history completion");
    assert_eq!(completed.load(Ordering::Acquire), expected);
    let delta_reads = service.layout_validation_reads_for_test() - warm_reads;
    assert!(delta_reads <= MAX_DELTA_IO);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_hotspots_discard_analysis_when_snapshot_changes_during_read() {
    let fixture = Fixture::build();
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("started index")
        .into_commit_index_status()
        .expect("index status");
    local_completed(&fixture, &started.snapshot).await;
    let admission = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        fixture.admission(),
        HistoryOwner::in_process(),
    )
    .expect("history admission");
    let history = fixture.history();
    let calls = AtomicUsize::new(0);
    let replaced = AtomicBool::new(false);
    let checkpoint = || {
        if calls.fetch_add(1, Ordering::AcqRel) == HOTSPOT_ANALYSIS_CHECKPOINT {
            git(&fixture.path, &["commit", "--allow-empty", "-m", "replacement"]);
            let replacement = history.start_admitted_history(
                fixture.path.to_str().expect("repository path").to_owned(),
                None,
                admission.clone(),
                false,
            )?;
            assert_ne!(replacement.snapshot, started.snapshot);
            replaced.store(true, Ordering::Release);
        }
        Ok(())
    };
    let result = history
        .file_hotspots(&admission, &started.snapshot, 0, &checkpoint)
        .expect("hotspot read state");
    assert!(replaced.load(Ordering::Acquire));
    assert_eq!(result, FileHotspots::SnapshotReplaced);
}

impl Drop for ResumeOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

async fn local_completed(fixture: &Fixture, snapshot: &str) -> HistoryIndexStatus {
    let deadline = Instant::now() + INDEX_SETTLE;
    loop {
        let status = fixture
            .read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await
            .unwrap()
            .into_commit_index_progress()
            .unwrap();
        if status.is_complete {
            return status;
        }
        assert!(Instant::now() < deadline, "the index worker never completed");
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test]
async fn indexed_history_read_emits_bounded_raw_message_sample() {
    let fixture = Fixture::build();
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    let completed = local_completed(&fixture, &started.snapshot).await;
    assert_eq!(completed.indexed_count, COMMITS as u64);
    std::fs::write(fixture.path.join("staged.txt"), "draft").unwrap();
    git(&fixture.path, &["add", "staged.txt"]);
    let request = ReadOperation::MessageInsightsSample {};
    let result = fixture.read(request.clone()).await.unwrap();
    result.validate_indexed_history(&request).unwrap();
    let ReadResult::MessageInsightsSample(sample) = result else {
        panic!("expected raw message sample");
    };
    assert_eq!(sample.bound, workspace_runtime::message_insights::SAMPLE_LIMIT);
    assert_eq!(sample.subjects.len(), COMMITS);
    assert!(!sample.subjects.is_empty());
    assert_eq!(sample.subjects[0], format!("commit {}", COMMITS - 1));
    assert!(!sample.staged_paths.is_empty());
    assert_eq!(sample.staged_paths, vec!["staged.txt".to_owned()]);
    assert!(sample.history_complete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pin_change_relayouts_before_serving_any_chunk() {
    let fixture = Fixture::build();
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("start")
        .into_commit_index_status()
        .expect("status");
    let completed = local_completed(&fixture, &started.snapshot).await;
    assert_eq!(completed.indexed_count, COMMITS as u64);
    let initial = fixture
        .read(ReadOperation::CommitRange {
            snapshot: started.snapshot.clone(),
            start: 0,
            count: COMMITS as u32,
            pinned_sha: None,
        })
        .await
        .expect("unpinned range")
        .into_commit_range()
        .expect("range");
    assert_eq!(initial.nodes.len(), COMMITS);
    let output = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["rev-parse", "HEAD~5"])
        .output()
        .expect("pin query");
    assert!(output.status.success());
    let pin = String::from_utf8(output.stdout).expect("pin text").trim().to_owned();
    assert_eq!(pin.len(), 40);
    let operation = |start, count| ReadOperation::CommitRange {
        snapshot: started.snapshot.clone(),
        start,
        count,
        pinned_sha: Some(pin.clone()),
    };
    let requested = fixture
        .read(operation(0, 6))
        .await
        .expect("pending is a range result")
        .into_commit_range()
        .expect("pending range");
    assert!(requested.layout_pending || requested.layout.len() == 6);
    let deadline = Instant::now() + SETTLE;
    let first = loop {
        let range = fixture
            .read(operation(0, 6))
            .await
            .expect("pinned range")
            .into_commit_range()
            .expect("first pinned chunk");
        if range.layout.len() == 6 {
            break range;
        }
        assert!(range.layout_pending);
        assert!(Instant::now() < deadline, "pinned layout never completed");
        tokio::time::sleep(POLL).await;
    };
    let second = fixture
        .read(operation(6, 6))
        .await
        .expect("second pinned chunk")
        .into_commit_range()
        .expect("range");
    assert_eq!(first.layout.len() + second.layout.len(), COMMITS);
    let expected = git_engine::layout_commits(&initial.nodes, Some(&pin));
    assert_eq!(expected.len(), COMMITS);
    assert_eq!(first.layout.into_iter().chain(second.layout).collect::<Vec<_>>(), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn non_head_pin_rows_arrive_during_indexing_and_pin_change_keeps_the_history_walk() {
    let fixture = Fixture::build();
    for index in COMMITS..PAUSED_HISTORY_COMMITS {
        git(&fixture.path, &["commit", "--allow-empty", "-m", &format!("commit {index}")]);
    }
    let release = ResumeOnDrop(Arc::clone(&fixture.resume));
    fixture.pause_requested.store(true, Ordering::Release);
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("start")
        .into_commit_index_status()
        .expect("status");
    let deadline = Instant::now() + SETTLE;
    while !fixture.paused.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "first index batch did not arrive");
        tokio::time::sleep(POLL).await;
    }
    let events_before = fixture.events.lock().expect("events").len();
    assert!(events_before >= 2);
    let pin = |steps: usize| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .args(["rev-parse", &format!("HEAD~{steps}")])
            .output()
            .expect("pin query");
        assert!(output.status.success());
        String::from_utf8(output.stdout).expect("pin text").trim().to_owned()
    };
    let pins = [pin(5), pin(6)];
    assert_eq!(pins.len(), 2);
    let common = fixture.admission().common().to_path_buf();
    let mut early = Vec::new();
    for selected in &pins {
        let operation = || ReadOperation::CommitRange {
            snapshot: started.snapshot.clone(),
            start: 0,
            count: 8,
            pinned_sha: Some(selected.clone()),
        };
        let first = fixture
            .read(operation())
            .await
            .expect("pending read")
            .into_commit_range()
            .expect("pending payload");
        assert!(first.layout_pending || first.layout.len() == 8);
        let heavy = tokio::time::timeout(
            Duration::from_secs(2),
            fixture.scheduler.run(
                GitOperationKind::HeavyRead,
                Some(common.clone()),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                |_| Ok(1_u32),
            ),
        )
        .await
        .expect("pin worker must leave heavy reads available")
        .expect("heavy read");
        assert_eq!(heavy, 1);
        let range = loop {
            let range = fixture
                .read(operation())
                .await
                .expect("progressive read")
                .into_commit_range()
                .expect("range payload");
            if range.layout.len() == 8 {
                break range;
            }
            assert!(range.layout_pending);
            assert!(Instant::now() < deadline, "pin layout did not reach the first rows");
            tokio::time::sleep(POLL).await;
        };
        assert_eq!(range.nodes.len(), 8);
        early.push(range.layout);
        let status = fixture
            .read(ReadOperation::CommitIndexProgress { snapshot: started.snapshot.clone() })
            .await
            .expect("progress")
            .into_commit_index_progress()
            .expect("status");
        assert_eq!(status.indexed_count, PAUSED_INDEX_BATCH as u64);
        assert!(!status.is_complete);
    }
    assert_eq!(early.len(), pins.len());
    assert_ne!(early[0], early[1]);
    assert_eq!(fixture.events.lock().expect("events").len(), events_before);
    release.0.store(true, Ordering::Release);
    let completed = local_completed(&fixture, &started.snapshot).await;
    assert_eq!(completed.indexed_count, PAUSED_HISTORY_COMMITS as u64);
    let full = fixture
        .read(ReadOperation::CommitRange {
            snapshot: started.snapshot,
            start: 0,
            count: PAUSED_HISTORY_COMMITS as u32,
            pinned_sha: None,
        })
        .await
        .expect("full history")
        .into_commit_range()
        .expect("range");
    assert_eq!(full.nodes.len(), PAUSED_HISTORY_COMMITS);
    for (selected, observed) in pins.iter().zip(early) {
        let expected = git_engine::layout_commits(&full.nodes, Some(selected));
        assert_eq!(expected.len(), PAUSED_HISTORY_COMMITS);
        assert_eq!(observed, expected[..8]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_ranges_survive_history_messages_above_the_old_layout_cap() {
    let fixture = Fixture::build();
    let message = fixture.path.join("large-message.txt");
    std::fs::write(&message, format!("large message\n\n{}", "x".repeat(LARGE_MESSAGE_BYTES)))
        .expect("message fixture");
    let message_path = message.to_str().expect("message path");
    for _ in 0..LARGE_HISTORY_NODES {
        git(&fixture.path, &["commit", "--allow-empty", "-F", message_path]);
    }
    let message_bytes = std::fs::metadata(&message).expect("message size").len();
    assert!(message_bytes * LARGE_HISTORY_NODES as u64 > OLD_LAYOUT_CAP_BYTES as u64);
    let expected = (LARGE_HISTORY_NODES + COMMITS) as u64;
    let output = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["rev-list", "--count", "HEAD"])
        .output()
        .expect("population query");
    assert!(output.status.success());
    let actual: u64 =
        String::from_utf8(output.stdout).expect("count text").trim().parse().expect("count");
    assert!(actual >= 2);
    assert_eq!(actual, expected);
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("start")
        .into_commit_index_status()
        .expect("status");
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status = fixture
            .read(ReadOperation::CommitIndexProgress { snapshot: started.snapshot.clone() })
            .await
            .expect("progress")
            .into_commit_index_progress()
            .expect("progress payload");
        if status.is_complete {
            assert_eq!(status.indexed_count, expected);
            break;
        }
        assert!(Instant::now() < deadline, "large history did not finish indexing");
        tokio::time::sleep(POLL).await;
    }
    let first = fixture
        .read(ReadOperation::CommitRange {
            snapshot: started.snapshot.clone(),
            start: 0,
            count: 2,
            pinned_sha: None,
        })
        .await
        .expect("first range")
        .into_commit_range()
        .expect("first payload");
    let last = fixture
        .read(ReadOperation::CommitRange {
            snapshot: started.snapshot,
            start: expected - 1,
            count: 1,
            pinned_sha: None,
        })
        .await
        .expect("last range")
        .into_commit_range()
        .expect("last payload");
    assert_eq!(first.layout.len(), 2);
    assert_eq!(last.layout.len(), 1);
    assert_eq!(last.layout[0].row as u64, expected - 1);
}

async fn owned_completed(fixture: &Fixture, owner: &str, snapshot: &str) -> HistoryIndexStatus {
    let deadline = Instant::now() + SETTLE;
    loop {
        let status = fixture
            .owned_read(owner, ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await
            .unwrap()
            .into_commit_index_progress()
            .unwrap();
        if status.is_complete {
            return status;
        }
        assert!(Instant::now() < deadline, "the owned index worker never completed");
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_operations_and_file_history_execute_against_a_real_repository() {
    let fixture = Fixture::build();
    let file = "inspected.txt";
    std::fs::write(fixture.path.join(file), "indexed\n").unwrap();
    git(&fixture.path, &["add", file]);
    git(&fixture.path, &["commit", "--amend", "--no-edit"]);
    let expected = revision_shas(&fixture.path);

    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert!(!started.snapshot.is_empty(), "a real snapshot token must be captured");
    let snapshot = started.snapshot.clone();

    let complete = local_completed(&fixture, &snapshot).await;
    assert_eq!(complete.snapshot, snapshot);
    assert_eq!(complete.indexed_count, COMMITS as u64);
    assert_eq!(complete.total_count, Some(COMMITS as u64));

    let admission = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        fixture.admission(),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let order = fixture.history().completed_commit_order(&admission).unwrap().unwrap();
    assert_eq!(order.len(), complete.indexed_count as usize);
    let history = fixture
        .read(ReadOperation::FileHistory { path: file.to_owned(), revision: None })
        .await
        .unwrap()
        .into_file_history()
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].sha, order[0]);

    let range = fixture
        .read(ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 0,
            count: COMMITS as u32,
            pinned_sha: None,
        })
        .await
        .unwrap()
        .into_commit_range()
        .unwrap();
    assert_eq!(range.nodes.len(), COMMITS, "the whole indexed extent must be readable");
    assert_eq!(range.start, 0);
    assert_eq!(range.indexed_count, COMMITS as u64);
    assert!(range.is_complete);
    let observed: BTreeSet<String> = range.nodes.iter().map(|node| node.sha.clone()).collect();
    assert_eq!(observed.len(), COMMITS, "indexed rows must not repeat a commit");
    assert_eq!(observed, expected);

    let first = fixture
        .read(ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 0,
            count: 1,
            pinned_sha: None,
        })
        .await
        .unwrap()
        .into_commit_range()
        .unwrap();
    let second = fixture
        .read(ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 1,
            count: 1,
            pinned_sha: None,
        })
        .await
        .unwrap()
        .into_commit_range()
        .unwrap();
    assert_eq!(first.nodes.len(), 1);
    assert_eq!(second.nodes.len(), 1);
    assert_eq!(first.layout.len(), first.nodes.len());
    assert_eq!(second.layout.len(), second.nodes.len());
    assert_eq!(first.layout[0], range.layout[0]);
    assert_eq!(second.layout[0], range.layout[1]);
    assert_eq!(first.layout[0].edges.len(), 1);
    assert_eq!(first.layout[0].edges[0].parent_sha, second.nodes[0].sha);
    assert_eq!(first.layout[0].edges[0].parent_row, second.layout[0].row);
    assert_eq!(first.layout[0].edges[0].parent_lane, second.layout[0].lane);
    assert_eq!(second.layout[0].row, 1);

    let mut positions = Vec::new();
    for (ordinal, node) in range.nodes.iter().enumerate() {
        let position = fixture
            .read(ReadOperation::CommitPosition {
                snapshot: snapshot.clone(),
                sha: node.sha.clone(),
            })
            .await
            .unwrap()
            .into_commit_position()
            .unwrap();
        positions.push((position, Some(ordinal as u64)));
    }
    assert_eq!(positions.len(), COMMITS);
    assert!(
        positions.iter().all(|(actual, expected)| actual == expected),
        "each indexed ordinal must resolve its own commit: {positions:?}"
    );

    let absent = fixture
        .read(ReadOperation::CommitPosition {
            snapshot: snapshot.clone(),
            sha: ABSENT_SHA.to_owned(),
        })
        .await
        .unwrap()
        .into_commit_position()
        .unwrap();
    assert_eq!(absent, None);

    let events = fixture.events.lock().unwrap().clone();
    assert!(!events.is_empty(), "ingestion must publish real progress");
    assert!(events.iter().all(|token| *token == snapshot));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_session_owner_cannot_reach_another_owners_indexed_worker() {
    let fixture = Fixture::build();
    let started = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    let snapshot = started.snapshot.clone();
    assert!(!snapshot.is_empty());

    let owner_progress = fixture
        .owned_read(OWNER_A, ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() })
        .await
        .unwrap()
        .into_commit_index_progress()
        .unwrap();
    assert_eq!(owner_progress.snapshot, snapshot, "the owning session must keep reading its index");

    let borrowed = [
        ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() },
        ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 0,
            count: 1,
            pinned_sha: None,
        },
        ReadOperation::CommitPosition { snapshot: snapshot.clone(), sha: ABSENT_SHA.to_owned() },
    ];
    let mut foreign = Vec::new();
    for operation in borrowed {
        foreign.push(fixture.owned_read(OWNER_B, operation).await);
    }
    assert_eq!(foreign.len(), 3, "every borrowed-snapshot operation must be attempted");
    assert!(
        foreign.iter().all(Result::is_err),
        "a copied snapshot token must not read another owner's index"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_owners_pin_maintenance_preserves_the_other_owners_layout() {
    let fixture = Fixture::build();
    let started = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .expect("owner A start")
        .into_commit_index_status()
        .expect("status");
    owned_completed(&fixture, OWNER_A, &started.snapshot).await;
    let deadline = Instant::now() + SETTLE;
    let second = loop {
        match fixture
            .owned_read(
                OWNER_B,
                ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
            )
            .await
        {
            Ok(result) => break result.into_commit_index_status().expect("status"),
            Err(error) => {
                assert!(Instant::now() < deadline, "owner B did not start: {error}");
                tokio::time::sleep(POLL).await;
            }
        }
    };
    assert_eq!(second.snapshot, started.snapshot);
    owned_completed(&fixture, OWNER_B, &started.snapshot).await;
    let full = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitRange {
                snapshot: started.snapshot.clone(),
                start: 0,
                count: COMMITS as u32,
                pinned_sha: None,
            },
        )
        .await
        .expect("full")
        .into_commit_range()
        .expect("range");
    assert_eq!(full.nodes.len(), COMMITS);
    let pins = [full.nodes[3].sha.clone(), full.nodes[4].sha.clone()];
    assert_eq!(pins.len(), 2);
    for (owner, pin) in [(OWNER_A, &pins[0]), (OWNER_B, &pins[1])] {
        let deadline = Instant::now() + SETTLE;
        loop {
            let range = fixture
                .owned_read(
                    owner,
                    ReadOperation::CommitRange {
                        snapshot: started.snapshot.clone(),
                        start: 0,
                        count: COMMITS as u32,
                        pinned_sha: Some((*pin).clone()),
                    },
                )
                .await
                .expect("pinned")
                .into_commit_range()
                .expect("range");
            if !range.layout_pending {
                assert_eq!(range.layout.len(), COMMITS);
                break;
            }
            assert!(Instant::now() < deadline, "pinned layout did not finish");
            tokio::time::sleep(POLL).await;
        }
    }
    let retained = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitRange {
                snapshot: started.snapshot,
                start: 0,
                count: COMMITS as u32,
                pinned_sha: Some(pins[0].clone()),
            },
        )
        .await
        .expect("retained pin")
        .into_commit_range()
        .expect("range");
    assert_eq!(retained.layout.len(), COMMITS);
    assert!(!retained.layout_pending);
    assert_eq!(retained.layout, git_engine::layout_commits(&full.nodes, Some(&pins[0])));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_indexed_requests_are_refused_before_repository_admission() {
    let fixture = Fixture::build();
    let ungranted = tempfile::tempdir().unwrap();
    let ungranted_path = ungranted.path().canonicalize().unwrap();
    git(&ungranted_path, &["init", "-b", "main"]);

    let malformed = vec![
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 0,
            pinned_sha: None,
        },
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 5001,
            pinned_sha: None,
        },
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: u64::MAX,
            count: 1,
            pinned_sha: None,
        },
        ReadOperation::CommitIndexProgress { snapshot: String::new() },
        ReadOperation::CommitPosition {
            snapshot: "snapshot".to_owned(),
            sha: "not-a-sha".to_owned(),
        },
    ];
    let mut refusals = Vec::new();
    for operation in malformed {
        refusals.push(
            execute_read(
                Arc::clone(&fixture.scope),
                &fixture.scheduler,
                fixture.services.clone(),
                ungranted_path.clone(),
                operation,
                None,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .await,
        );
    }
    assert_eq!(refusals.len(), 5, "every malformed request must be attempted");
    assert!(
        refusals.iter().all(|outcome| matches!(outcome, Err(Error::Validation { .. }))),
        "wire validation must precede admission: {refusals:?}"
    );

    let admitted = execute_read(
        Arc::clone(&fixture.scope),
        &fixture.scheduler,
        fixture.services.clone(),
        ungranted_path,
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 1,
            pinned_sha: None,
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(
        matches!(admitted, Err(Error::RepositoryNotInSession { .. })),
        "a well formed request on an ungranted repository must reach the grant refusal"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_reads_refuse_when_no_history_service_is_supplied() {
    let fixture = Fixture::build();
    let bare = ReadServices::default();
    let operations = vec![
        ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        ReadOperation::CommitIndexProgress { snapshot: "snapshot".to_owned() },
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 1,
            pinned_sha: None,
        },
        ReadOperation::CommitPosition {
            snapshot: "snapshot".to_owned(),
            sha: ABSENT_SHA.to_owned(),
        },
    ];
    let mut refusals = Vec::new();
    for operation in operations {
        refusals.push(
            execute_read(
                Arc::clone(&fixture.scope),
                &fixture.scheduler,
                bare.clone(),
                fixture.path.clone(),
                operation,
                None,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .await,
        );
    }
    assert_eq!(refusals.len(), 4);
    assert!(
        refusals.iter().all(|outcome| matches!(outcome, Err(Error::Ipc { .. }))),
        "an absent index service is a typed failure, never an empty success: {refusals:?}"
    );

    let status = execute_read(
        Arc::clone(&fixture.scope),
        &fixture.scheduler,
        bare,
        fixture.path.clone(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_status()
    .unwrap();
    assert!(status.head.is_some(), "the ordinary read control must still succeed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_an_owner_joins_its_worker_before_a_replacement_is_admitted() {
    let fixture = Fixture::build();
    let started = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    let snapshot = started.snapshot.clone();

    let history = fixture.history();
    tokio::task::spawn_blocking(move || history.stop_owner_scope(SCOPE_A)).await.unwrap().unwrap();

    let orphaned = fixture
        .owned_read(OWNER_A, ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() })
        .await;
    assert!(orphaned.is_err(), "a joined owner keeps no live snapshot");

    let restarted = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert_eq!(restarted.snapshot, snapshot, "the same refs must capture the same snapshot");
    let complete = owned_completed(&fixture, OWNER_A, &snapshot).await;
    assert_eq!(complete.indexed_count, COMMITS as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_grant_does_not_stop_an_owner_with_a_prefix_collision() {
    let fixture = Fixture::build();
    let first = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    owned_completed(&fixture, OWNER_A, &first.snapshot).await;
    let deadline = Instant::now() + SETTLE;
    let second = loop {
        match fixture
            .owned_read(
                OWNER_A_PREFIX,
                ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
            )
            .await
        {
            Ok(result) => break result.into_commit_index_status().unwrap(),
            Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy }) => {
                assert!(
                    Instant::now() < deadline,
                    "the first index worker never released capacity"
                );
                tokio::time::sleep(POLL).await;
            }
            Err(error) => panic!("unexpected index error: {error}"),
        }
    };
    owned_completed(&fixture, OWNER_A_PREFIX, &second.snapshot).await;

    let history = fixture.history();
    tokio::task::spawn_blocking(move || history.stop_owner_scope(OWNER_A)).await.unwrap().unwrap();

    let progress = fixture
        .owned_read(
            OWNER_A_PREFIX,
            ReadOperation::CommitIndexProgress { snapshot: second.snapshot },
        )
        .await;
    assert!(progress.is_ok(), "the prefix-colliding owner keeps its snapshot");
}

#[tokio::test]
async fn revealing_a_commit_over_a_warm_index_stays_within_the_latency_budget() {
    let mut measured = Vec::new();
    for (commits, budget) in REVEAL_LATENCY_BUDGETS {
        let fixture = Fixture::build_large(commits);
        let read = |operation| fixture.read(operation);
        let snapshot = open_index(&read, None).await.unwrap();
        let completed = local_completed(&fixture, &snapshot).await;
        assert_eq!(completed.indexed_count, commits as u64);
        let middle = revision_at(&fixture.path, &format!("HEAD~{}", commits / 2));
        let (warm_sha, warm) =
            reveal_window(&read, Some(&snapshot), &middle, None, None).await.unwrap();
        assert_eq!(warm_sha, middle);
        assert!(matches!(warm, RevealOutcome::Window(_)));
        let reads = AtomicUsize::new(0);
        let (fixture_ref, reads_ref) = (&fixture, &reads);
        let counted = move |operation: ReadOperation| async move {
            reads_ref.fetch_add(1, Ordering::SeqCst);
            fixture_ref.read(operation).await
        };
        let mut samples = Vec::with_capacity(REVEAL_LATENCY_SAMPLES);
        let mut outcome = warm;
        for _ in 0..REVEAL_LATENCY_SAMPLES {
            let started = Instant::now();
            (_, outcome) =
                reveal_window(&counted, Some(&snapshot), &middle, None, None).await.unwrap();
            samples.push(started.elapsed());
        }
        assert_eq!(
            reads.load(Ordering::SeqCst),
            REVEAL_LATENCY_SAMPLES,
            "a warm reveal is one read at {commits} commits"
        );
        let RevealOutcome::Window(range) = outcome else {
            panic!("an indexed commit must resolve to a window");
        };
        assert_eq!(range.nodes.len(), REVEAL_WINDOW_ROWS as usize, "the window must be full");
        assert!(range.nodes.iter().any(|node| node.sha == middle));
        samples.sort();
        let median = samples[samples.len() / 2];
        let slowest = samples[samples.len() - 1];
        assert!(
            median <= budget && slowest <= budget,
            "median {median:?} and slowest {slowest:?} of {REVEAL_LATENCY_SAMPLES} reveal reads at {commits} commits, budget {budget:?}"
        );
        measured.push(commits);
    }
    assert_eq!(
        measured,
        REVEAL_LATENCY_BUDGETS.map(|(commits, _)| commits),
        "every history length must be measured"
    );
}

#[tokio::test]
async fn revealing_an_absent_commit_over_a_complete_index_is_revision_not_found() {
    let fixture = Fixture::build();
    let read = |operation| fixture.read(operation);
    let snapshot = open_index(&read, None).await.unwrap();
    local_completed(&fixture, &snapshot).await;
    let outcome = reveal_window(&read, Some(&snapshot), ABSENT_SHA, None, None).await;
    assert!(matches!(outcome, Err(Error::RevisionNotFound { .. })));
}

#[tokio::test]
async fn revealing_an_invalid_revision_spec_keeps_the_engine_error() {
    let fixture = Fixture::build();
    let revision = "HEAD^{bogus}";
    assert!(matches!(
        git_engine::resolve_revision(fixture.path.to_str().unwrap(), revision),
        Err(Error::RevisionInvalid { .. })
    ));
    let read = |operation| fixture.read(operation);
    let snapshot = open_index(&read, None).await.unwrap();
    let outcome =
        fixture.read(ReadOperation::RevealCommit { snapshot, revision: revision.to_owned() }).await;
    assert!(
        matches!(outcome, Err(Error::RevisionInvalid { revision: actual }) if actual == revision)
    );
}

#[tokio::test]
async fn revealing_a_malformed_revision_returns_the_typed_error_without_retrying() {
    let fixture = Fixture::build();
    let reads = AtomicUsize::new(0);
    let (fixture_ref, reads_ref) = (&fixture, &reads);
    let counted = move |operation: ReadOperation| async move {
        reads_ref.fetch_add(1, Ordering::SeqCst);
        fixture_ref.read(operation).await
    };
    let outcome = reveal_window(&counted, None, "main..main", None, None).await;
    assert!(matches!(outcome, Err(Error::RevisionInvalid { .. })));
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}

fn revision_at(path: &Path, revision: &str) -> String {
    let output =
        Command::new("git").arg("-C").arg(path).args(["rev-parse", revision]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn revealing_a_canonical_commit_outside_the_snapshot_looks_up_position_once() {
    let fixture = Fixture::build();
    let snapshot = open_index(&|operation| fixture.read(operation), None).await.unwrap();
    let completed = local_completed(&fixture, &snapshot).await;
    assert_eq!(completed.indexed_count, COMMITS as u64);
    git(&fixture.path, &["commit", "--allow-empty", "-m", "outside snapshot"]);
    let sha = revision_at(&fixture.path, "HEAD");
    let mut counts = Vec::new();
    for revision in [sha.clone(), "HEAD".to_owned()] {
        let checkpoints = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&checkpoints);
        let result = execute_admitted_read(
            ReadAuthority::new(
                Arc::clone(&fixture.scope),
                fixture.admission(),
                HistoryOwner::in_process(),
            ),
            &fixture.scheduler,
            fixture.services.clone(),
            ReadOperation::RevealCommit { snapshot: snapshot.clone(), revision },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap()
        .into_reveal_commit()
        .unwrap();
        assert_eq!(result.sha, sha);
        assert!(result.range.is_none());
        counts.push(checkpoints.load(Ordering::SeqCst));
    }
    assert_eq!(counts.len(), 2);
    assert!(counts[1] > 0);
    assert_eq!(counts[0], counts[1]);
}

#[tokio::test]
async fn revealing_an_annotated_tag_object_id_finds_its_indexed_commit() {
    let fixture = Fixture::build();
    let read = |operation| fixture.read(operation);
    let snapshot = open_index(&read, None).await.unwrap();
    let completed = local_completed(&fixture, &snapshot).await;
    assert_eq!(completed.indexed_count, COMMITS as u64);
    git(&fixture.path, &["tag", "-a", "reveal-tag", "-m", "annotation"]);
    let tag = revision_at(&fixture.path, "reveal-tag");
    let commit = revision_at(&fixture.path, "HEAD");
    assert_ne!(tag, commit);
    let result = read(ReadOperation::RevealCommit { snapshot, revision: tag })
        .await
        .unwrap()
        .into_reveal_commit()
        .unwrap();
    assert_eq!(result.sha, commit);
    let nodes = result.range.expect("indexed window").nodes;
    assert!(!nodes.is_empty());
    assert!(nodes.iter().any(|node| node.sha == commit));
}

#[tokio::test]
async fn open_index_preserves_the_admission_deadline_without_an_outer_retry() {
    let calls = AtomicUsize::new(0);
    let read = |_: ReadOperation| {
        calls.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy }))
    };
    let result = tokio::time::timeout(POLL, open_index(&read, None)).await;
    assert!(matches!(result, Ok(Err(Error::HistoryIndexRetry { .. }))));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
