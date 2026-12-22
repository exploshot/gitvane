use super::*;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

const UNRELATED_RETIREMENT_WAIT: Duration = Duration::from_millis(100);
const CAPACITY_CHILD: &str = "GITVANE_HISTORY_CAPACITY_TEST_CHILD";
const CAPACITY_TEST: &str =
    "history_index::tests::history_index_worker_leaves_capacity_for_foreground_reads";

#[test]
fn worker_release_publishes_progress_after_capacity_is_available() {
    let (progress, mut receiver) = watch::channel(None);
    let finished = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AdmissionReady::default());
    let release = WorkerRelease {
        finished: Arc::clone(&finished),
        ready: Arc::clone(&ready),
        progress,
        repo: "released".to_owned(),
    };
    assert!(!receiver.has_changed().expect("progress open"));
    drop(release);
    assert!(finished.load(Ordering::Acquire));
    assert_eq!(ready.generation.load(Ordering::Acquire), 1);
    assert_eq!(receiver.borrow_and_update().as_deref(), Some("released"));
}

#[tokio::test]
async fn history_retry_job_identity_survives_submission_reordering() {
    let scope = Path::new("/history/retry");
    let first = history_job(scope).expect("first history job");
    let retry = history_job(scope).expect("retry history job");
    assert!(first.sequence < retry.sequence);
    assert_ne!(first.query_key, retry.query_key);
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let completed = Arc::new(AtomicUsize::new(0));
    let newer_completed = Arc::clone(&completed);
    scheduler
        .run(GitOperationKind::BackgroundRead, Some(scope.to_path_buf()), Some(retry), move |_| {
            newer_completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .expect("newer submission");
    let older_completed = Arc::clone(&completed);
    scheduler
        .run(GitOperationKind::BackgroundRead, Some(scope.to_path_buf()), Some(first), move |_| {
            older_completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .expect("older submission cannot reject history retry");
    assert!(completed.load(Ordering::SeqCst) > 0);
}

#[test]
fn one_commit_update_computes_churn_for_one_oid() {
    use shared_types::Signature;

    const ORIGINAL_COMMITS: usize = 3;
    const COMMIT_TIMESTAMP: i64 = 86_400;
    let db = store::open_in_memory().expect("store");
    let nodes = (1..=ORIGINAL_COMMITS + 1)
        .map(|index| {
            let author = Signature {
                name: "Author".to_owned(),
                email: "author@example.test".to_owned(),
                timestamp: COMMIT_TIMESTAMP,
                offset_minutes: 0,
            };
            CommitNode {
                sha: format!("{index:040x}"),
                parents: Vec::new(),
                author: author.clone(),
                committer: author,
                summary: format!("commit {index}"),
                body: None,
            }
        })
        .collect::<Vec<_>>();
    let original = &nodes[..ORIGINAL_COMMITS];
    let activity = original
        .iter()
        .map(|node| ActivityCommit {
            sha: node.sha.clone(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            timestamp: node.committer.timestamp,
            additions: 1,
            deletions: 2,
        })
        .collect::<Vec<_>>();
    let membership = original.iter().map(|node| node.sha.clone()).collect::<HashSet<_>>();
    assert!(membership.len() > 1);
    store::begin_repository_activity(&db, "repo", "before", 0).expect("begin counts");
    store::append_repository_activity(&db, "repo", "before", 0, activity.len(), &activity)
        .expect("append counts");
    store::finish_repository_activity(&db, "repo", "before", activity.len() as u64, &membership)
        .expect("finish counts");
    store::begin_repository_activity_lines(&db, "repo", "before", activity.len() as u64)
        .expect("begin lines");
    store::append_repository_activity_lines(&db, "repo", "before", 0, &activity)
        .expect("append lines");
    store::finish_repository_activity_lines(
        &db,
        "repo",
        "before",
        activity.len() as u64,
        || Ok(()),
    )
    .expect("finish lines");
    let cached = store::get_repository_activity_line_statistics(&db, "repo", original)
        .expect("cached churn");
    assert_eq!(cached.iter().filter(|value| value.is_some()).count(), membership.len());

    store::begin_repository_activity_lines(&db, "repo", "after", nodes.len() as u64)
        .expect("begin updated lines");
    let mut churn_inputs = 0;
    let churn = activity_line_statistics(&db, "repo", &nodes, |missing| {
        churn_inputs += missing.len();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].sha, nodes[ORIGINAL_COMMITS].sha);
        Ok(vec![(3, 4)])
    })
    .expect("incremental churn");
    assert_eq!(churn_inputs, 1);
    assert_eq!(churn.len(), membership.len() + 1);
    assert_eq!(churn[..ORIGINAL_COMMITS], [(1, 2); ORIGINAL_COMMITS]);
    assert_eq!(churn[ORIGINAL_COMMITS], (3, 4));
}

#[tokio::test]
async fn complete_history_exposes_partial_activity_during_backfill() {
    use shared_types::repository_insights::{
        ActivityCommit, ActivityGrouping, ActivityQuery, RepositoryActivity,
    };
    use shared_types::{CommitNode, GraphLayoutRow, Signature};

    const SNAPSHOT: &str = "activity-backfill-snapshot";
    const STORE_KEY: &str = "activity-backfill-key";
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    let scope = Arc::new(RepositoryScope::default());
    let identity = dispatch::repository_identity_from_directory(&path).expect("identity");
    scope
        .grant_repository_identity(identity, &path, dispatch::GrantSource::UserDialog)
        .expect("grant");
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        Arc::new(scope.admit(&path).expect("admission")),
        HistoryOwner::in_process(),
    )
    .expect("history admission");
    let database = Arc::new(store::open_in_memory().expect("store"));
    store::begin_commit_index(&database, STORE_KEY, SNAPSHOT).expect("begin index");
    let sha = format!("{:040x}", 1);
    let author = Signature {
        name: "Author".into(),
        email: "author@example.test".into(),
        timestamp: 86_400,
        offset_minutes: 0,
    };
    let node = CommitNode {
        sha: sha.clone(),
        parents: Vec::new(),
        author: author.clone(),
        committer: author,
        summary: "cached only".into(),
        body: None,
    };
    let layout = GraphLayoutRow { sha: sha.clone(), row: 0, lane: 0, edges: Vec::new() };
    store::append_indexed_commits(&database, STORE_KEY, SNAPSHOT, 0, &[node], &[layout], &[])
        .expect("cached index node");
    let completed =
        store::finish_commit_index(&database, STORE_KEY, SNAPSHOT).expect("complete index");
    assert!(completed.is_complete);
    let service = HistoryIndexService::new(
        Arc::clone(&database),
        scope,
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    );
    let (release, waiting) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        waiting.recv_timeout(RETIREMENT_WAIT).expect("backfill release");
    });
    service.entries.lock().expect("entries").insert(
        (admission.owner.key().to_owned(), STORE_KEY.to_owned()),
        Entry {
            canonical_repo: path,
            authority: admission.clone(),
            repo: String::new(),
            snapshot: SNAPSHOT.to_owned(),
            refs: Vec::new(),
            store_key: STORE_KEY.to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
            worker: Some(worker),
            finished: Arc::new(AtomicBool::new(false)),
            total: Arc::new(AtomicU64::new(0)),
            failure: Arc::new(Mutex::new(None)),
            membership: Arc::new(Mutex::new(None)),
            preferred_pin: None,
            requested_pin: None,
            pin_failure: None,
            pin_workers: HashMap::new(),
            retired_pin_workers: Vec::new(),
            pin_guard: Arc::new(Mutex::new(())),
        },
    );
    let query = ActivityQuery {
        from_day: 1,
        through_day: 1,
        grouping: ActivityGrouping::Day,
        selection: None,
    };
    assert!(matches!(
        service.activity(&admission, SNAPSHOT, &query).expect("activity building"),
        RepositoryActivity::Building
    ));
    store::begin_repository_activity(&database, STORE_KEY, SNAPSHOT, 0).expect("begin backfill");
    let commit = ActivityCommit {
        sha: sha.clone(),
        summary: "cached only".into(),
        author: "Author".into(),
        timestamp: 86_400,
        additions: 0,
        deletions: 0,
    };
    store::append_repository_activity(
        &database,
        STORE_KEY,
        SNAPSHOT,
        0,
        1,
        std::slice::from_ref(&commit),
    )
    .expect("cached day");
    assert!(matches!(
        service.activity(&admission, SNAPSHOT, &query).expect("backfill in progress"),
        RepositoryActivity::Ready { .. }
    ));
    let membership = HashSet::from([sha]);
    assert_eq!(membership.len(), 1);
    store::finish_repository_activity(&database, STORE_KEY, SNAPSHOT, 1, &membership)
        .expect("finish backfill");
    let RepositoryActivity::Ready {
        counts_complete, lines_complete, is_complete, calendar, ..
    } = service.activity(&admission, SNAPSHOT, &query).expect("counts without diff work")
    else {
        panic!("expected count cache");
    };
    assert!(counts_complete);
    assert!(!lines_complete);
    assert!(!is_complete);
    assert_eq!(calendar.len(), 1);
    assert_eq!(calendar[0].commits, 1);
    store::begin_repository_activity_lines(&database, STORE_KEY, SNAPSHOT, 1)
        .expect("begin line backfill");
    store::append_repository_activity_lines(&database, STORE_KEY, SNAPSHOT, 0, &[commit])
        .expect("cached lines");
    store::finish_repository_activity_lines(&database, STORE_KEY, SNAPSHOT, 1, || Ok(()))
        .expect("finish line backfill");
    assert!(matches!(
        service.activity(&admission, SNAPSHOT, &query).expect("activity ready"),
        RepositoryActivity::Ready { is_complete: true, .. }
    ));
    release.send(()).expect("release backfill worker");
    service.shutdown().expect("shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn ownership_read_reports_snapshot_replaced_while_previous_index_is_stopping() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let (entered, blocked) = std::sync::mpsc::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let waiting = Mutex::new(waiting);
    let paused = AtomicBool::new(false);
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(move |_| {
            if !paused.swap(true, Ordering::AcqRel) {
                entered.send(()).expect("worker entered");
                waiting
                    .lock()
                    .expect("release lock")
                    .recv_timeout(RETIREMENT_WAIT)
                    .expect("release worker");
            }
        }),
    );
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, snapshot, admission.clone(), false).expect("start");
    blocked.recv_timeout(RETIREMENT_WAIT).expect("worker blocked");
    git(&path, &["commit", "--allow-empty", "-m", "two"]);
    let outcome = service.current_ownership_gaps(&repo, &admission, 0, None, &|| Ok(()));
    {
        let entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values().next().expect("previous entry");
        assert!(entry.cancel.load(Ordering::Acquire));
        assert!(!entry.finished.load(Ordering::Acquire));
    }
    release.send(()).expect("release");
    service.shutdown();
    assert_eq!(
        outcome.expect("stopping is a waiting state"),
        shared_types::repository_insights::OwnershipGaps::SnapshotReplaced
    );
}

#[tokio::test]
async fn current_hotspots_report_building_when_index_entries_are_at_capacity() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(|_| {}),
    );
    let release = Arc::new(AtomicBool::new(false));
    {
        let mut entries = service.entries.lock().expect("entries");
        for index in 0..MAX_ENTRIES {
            let worker_release = Arc::clone(&release);
            let worker = std::thread::spawn(move || {
                while !worker_release.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            });
            let store_key = format!("occupied-{index}");
            entries.insert(
                (admission.owner.key().to_owned(), store_key.clone()),
                Entry {
                    canonical_repo: path.clone(),
                    authority: admission.clone(),
                    repo: repo.clone(),
                    snapshot: "occupied".to_owned(),
                    refs: Vec::new(),
                    store_key,
                    cancel: Arc::new(AtomicBool::new(false)),
                    worker: Some(worker),
                    finished: Arc::new(AtomicBool::new(false)),
                    total: Arc::new(AtomicU64::new(UNKNOWN_TOTAL)),
                    failure: Arc::new(Mutex::new(None)),
                    membership: Arc::new(Mutex::new(None)),
                    preferred_pin: None,
                    requested_pin: None,
                    pin_failure: None,
                    pin_workers: HashMap::new(),
                    retired_pin_workers: Vec::new(),
                    pin_guard: Arc::new(Mutex::new(())),
                },
            );
        }
        assert_eq!(entries.len(), MAX_ENTRIES);
        let free_key = (admission.owner.key().to_owned(), "free".to_owned());
        assert!(matches!(
            evict_for_capacity(&entries, &free_key),
            Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::CapacityFull })
        ));
    }
    let started = Instant::now();
    let outcome = service.current_file_hotspots(&repo, &admission, 0, &|| Ok(()));
    let owners = service.current_ownership_gaps(&repo, &admission, 0, None, &|| Ok(()));
    let elapsed = started.elapsed();
    release.store(true, Ordering::Release);
    service.shutdown();
    assert!(elapsed < Duration::from_secs(1), "hotspot read waited for capacity: {elapsed:?}");
    assert_eq!(
        outcome.expect("capacity is a typed read"),
        crate::file_hotspots::FileHotspots::IndexBuilding
    );
    assert_eq!(
        owners.expect("ownership capacity is a typed read"),
        shared_types::repository_insights::OwnershipGaps::IndexBuilding
    );
}

#[test]
fn cancelled_index_work_is_refused_by_shared_checkpoint() {
    let cancel = AtomicBool::new(false);
    assert!(ensure_live(&cancel).is_ok());
    cancel.store(true, Ordering::Release);
    assert!(matches!(ensure_live(&cancel), Err(Error::HistoryIndexCancelled)));
}

#[test]
fn retired_pin_failure_retention_is_bounded_and_reports_overflow() {
    let owner = HistoryOwner::in_process();
    let retained = Mutex::new(Vec::new());
    let failures = (0..=MAX_RETIREMENT_FAILURES)
        .map(|index| invalid(format!("retired pin failure {index}")))
        .collect::<Vec<_>>();
    let population = failures.len();
    assert!(population > MAX_RETIREMENT_FAILURES);
    let error =
        retain_retirement_failures(&retained, &owner, failures).expect_err("overflow is reported");
    assert!(matches!(
        error,
        Error::HistoryPinRetirementOverflow { limit, dropped: 1 }
            if limit == MAX_RETIREMENT_FAILURES
    ));
    assert_eq!(retained.lock().expect("retained failures").len(), MAX_RETIREMENT_FAILURES);
}

#[tokio::test]
async fn admission_checkpoint_failure_does_not_cancel_an_active_index_worker() {
    const SNAPSHOT: &str = "admission-checkpoint-snapshot";
    const STORE_KEY: &str = "admission-checkpoint-key";

    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    let scope = Arc::new(RepositoryScope::default());
    let identity = dispatch::repository_identity_from_directory(&path).expect("identity");
    scope
        .grant_repository_identity(identity.clone(), &path, dispatch::GrantSource::UserDialog)
        .expect("grant");
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        Arc::new(scope.admit(&path).expect("admission")),
        HistoryOwner::in_process(),
    )
    .expect("history admission");
    let database = Arc::new(store::open_in_memory().expect("store"));
    let service = HistoryIndexService::new(
        Arc::clone(&database),
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let (release_worker, wait_for_release) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        wait_for_release.recv_timeout(RETIREMENT_WAIT).expect("worker release");
    });
    let entry = Entry {
        canonical_repo: path,
        authority: admission.clone(),
        repo: String::new(),
        snapshot: SNAPSHOT.to_owned(),
        refs: Vec::new(),
        store_key: STORE_KEY.to_owned(),
        cancel: Arc::clone(&cancel),
        worker: Some(worker),
        finished: Arc::new(AtomicBool::new(false)),
        total: Arc::new(AtomicU64::new(UNKNOWN_TOTAL)),
        failure: Arc::new(Mutex::new(None)),
        membership: Arc::new(Mutex::new(None)),
        preferred_pin: None,
        requested_pin: None,
        pin_failure: None,
        pin_workers: HashMap::new(),
        retired_pin_workers: Vec::new(),
        pin_guard: Arc::new(Mutex::new(())),
    };
    let mut entries = HashMap::new();
    entries.insert((admission.owner.key().to_owned(), STORE_KEY.to_owned()), entry);
    assert!(scope.remove_repository_grant(identity.as_str()).expect("revoke grant"));
    let expected = admission.checkpoint().expect_err("revoked admission");

    let result = service.reclaim_or_reuse_entry(
        &entries,
        &(admission.owner.key().to_owned(), STORE_KEY.to_owned()),
        SNAPSHOT,
        STORE_KEY,
        &admission,
        false,
    );

    let error = result.expect_err("checkpoint failure propagates");
    assert_eq!(format!("{error:?}"), format!("{expected:?}"));
    assert!(!cancel.load(Ordering::Acquire));
    cancel.store(true, Ordering::Release);
    release_worker.send(()).expect("release worker");
    let entry = entries.remove(&(admission.owner.key().to_owned(), STORE_KEY.to_owned()));
    entry.expect("entry").worker.expect("worker").join().expect("worker result");
}

const RETIREMENT_WAIT: Duration = Duration::from_secs(10);
const SHUTDOWN_ADVANCE_WAIT: Duration = Duration::from_secs(2);
const JOIN_PENDING_PROBE: Duration = Duration::from_millis(200);

#[tokio::test]
async fn pinned_layout_refuses_a_worker_beyond_the_live_thread_cap() {
    let root = tempfile::tempdir().expect("repo directory");
    let canonical_repo = root.path().canonicalize().expect("canonical repo");
    git(&canonical_repo, &["init", "-b", "main"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&canonical_repo).expect("identity"),
        &canonical_repo,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = canonical_repo.to_str().expect("repo path").to_owned();
    let db = Arc::new(store::open_in_memory().expect("store"));
    let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot = "pin-cap-snapshot";
    let key = "pin-cap-key";
    store::begin_commit_index(&db, key, snapshot).expect("begin index");
    let release = Arc::new(AtomicBool::new(false));
    let mut pin_workers = HashMap::new();
    for index in 0..MAX_PIN_LAYOUT_WORKERS {
        let running = Arc::clone(&release);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !running.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            Ok(())
        });
        pin_workers.insert(
            format!("occupied-{index}"),
            PinWorker { cancel: Arc::new(AtomicBool::new(false)), handle },
        );
    }
    service.entries.lock().expect("entries").insert(
        (HistoryOwner::in_process().key().to_owned(), key.to_owned()),
        Entry {
            authority: admission.clone(),
            canonical_repo,
            repo,
            snapshot: snapshot.to_owned(),
            refs: Vec::new(),
            store_key: key.to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
            worker: None,
            finished: Arc::new(AtomicBool::new(true)),
            total: Arc::new(AtomicU64::new(0)),
            failure: Arc::new(Mutex::new(None)),
            membership: Arc::new(Mutex::new(None)),
            preferred_pin: None,
            requested_pin: None,
            pin_failure: None,
            pin_workers,
            retired_pin_workers: Vec::new(),
            pin_guard: Arc::new(Mutex::new(())),
        },
    );
    let outcome = service.0.range(
        &admission,
        snapshot,
        0,
        1,
        Some("0123456789abcdef0123456789abcdef01234567"),
    );
    release.store(true, Ordering::Release);
    service.shutdown();
    let error = outcome.expect_err("worker cap must refuse another pin");
    assert!(matches!(error, Error::Validation { reason } if reason == PIN_LAYOUT_WORKER_CAPACITY));
}

#[test]
fn start_gate_releases_only_on_sender_drop() {
    assert!(start_gate_when_retiring(false).is_none());
    let (start, worker): (
        std::sync::mpsc::Sender<std::convert::Infallible>,
        std::sync::mpsc::Receiver<std::convert::Infallible>,
    ) = start_gate_when_retiring(true).expect("retirement gate");
    assert!(matches!(worker.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
    drop(start);
    assert!(matches!(worker.recv(), Err(std::sync::mpsc::RecvError)));
}

#[tokio::test(flavor = "multi_thread")]
async fn retiring_start_releases_replacement_worker_after_join() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let target = Arc::new(Mutex::new(None::<String>));
    let (progress, observed) = std::sync::mpsc::channel();
    let progress_target = Arc::clone(&target);
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(move |value| {
            if progress_target.lock().expect("progress target").as_deref()
                == Some(value.snapshot.as_str())
            {
                progress.send(value.snapshot).expect("replacement progress");
            }
        }),
    );
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let initial =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, initial, admission.clone(), false).expect("initial start");
    settled(&service).await;
    let (stopping, stopped) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let populated_workers;
    {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        entry.cancel.store(true, Ordering::Release);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            stopping.send(()).expect("retired worker stopping");
            released.recv_timeout(RETIREMENT_WAIT).expect("retired worker release");
            Ok(())
        });
        entry.pin_workers.insert("pin".to_owned(), PinWorker { cancel, handle });
        for index in 1..MAX_PIN_LAYOUT_WORKERS {
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let handle = std::thread::spawn(move || -> Result<()> {
                while !worker_cancel.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
                Ok(())
            });
            entry.pin_workers.insert(format!("pin-{index}"), PinWorker { cancel, handle });
        }
        populated_workers = entry.pin_workers.len();
    }
    git(&path, &["commit", "--allow-empty", "-m", "two"]);
    let replacement = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("replacement snapshot");
    let replacement_token = replacement.identity().to_owned();
    let probe_admission = admission.clone();
    *target.lock().expect("progress target") = Some(replacement_token.clone());
    std::thread::scope(|threads| {
        let (finished, result) = std::sync::mpsc::channel();
        let start_service = &service;
        threads.spawn(move || {
            finished
                .send(start_service.start(repo, None, replacement, admission, true))
                .expect("replacement start result");
        });
        let stopped_worker = stopped.recv_timeout(RETIREMENT_WAIT);
        let pending_replacement = service.entries.try_lock().map(|entries| {
            entries.len() == 1
                && entries.values().any(|entry| {
                    entry.snapshot == replacement_token
                        && entry.worker.as_ref().is_some_and(|worker| !worker.is_finished())
                })
        });
        let progress_blocked = matches!(
            observed.recv_timeout(JOIN_PENDING_PROBE),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        let probe = (|| -> Result<CommitRange> {
            let key = service
                .entries
                .lock()
                .map_err(|_| invalid("history index lock poisoned"))?
                .values()
                .find(|entry| entry.snapshot == replacement_token)
                .ok_or_else(|| invalid("replacement entry missing"))?
                .store_key
                .clone();
            store::begin_commit_index(&service.db, &key, &replacement_token)?;
            service.0.range(
                &probe_admission,
                &replacement_token,
                0,
                1,
                Some("0123456789abcdef0123456789abcdef01234567"),
            )
        })();
        let release_result = release.send(());
        result.recv_timeout(RETIREMENT_WAIT).expect("replacement start").expect("start succeeds");
        release_result.expect("release retired worker");
        stopped_worker.expect("retired worker joined");
        assert_eq!(populated_workers, MAX_PIN_LAYOUT_WORKERS);
        assert!(pending_replacement.expect("start released entries lock"));
        assert!(progress_blocked, "replacement worker ran before retirement completed");
        assert!(matches!(
            probe,
            Err(Error::Validation { reason }) if reason == PIN_LAYOUT_WORKER_CAPACITY
        ));
    });
    assert_eq!(
        observed.recv_timeout(RETIREMENT_WAIT).expect("replacement worker released"),
        replacement_token
    );
    service.shutdown();
}

#[test]
fn cancelled_unregistered_worker_is_joined() {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (entered, started) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        while !worker_cancel.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        entered.send(()).expect("cancel observed");
        released.recv_timeout(RETIREMENT_WAIT).expect("worker release");
    });
    std::thread::scope(|threads| {
        let (finished, result) = std::sync::mpsc::channel();
        threads.spawn(move || {
            finished
                .send(cancel_and_join_unregistered_worker(&cancel, worker))
                .expect("join result");
        });
        started.recv_timeout(RETIREMENT_WAIT).expect("worker cancelled");
        assert!(matches!(
            result.recv_timeout(JOIN_PENDING_PROBE),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        release.send(()).expect("worker release");
        result.recv_timeout(RETIREMENT_WAIT).expect("worker joined").expect("join succeeded");
    });
}

#[tokio::test]
async fn history_index_worker_leaves_capacity_for_foreground_reads() {
    use dispatch::GitOperationKind;

    if std::env::var_os(CAPACITY_CHILD).is_none() {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .arg("--exact")
            .arg(CAPACITY_TEST)
            .arg("--nocapture")
            .env(CAPACITY_CHILD, "1")
            .output()
            .expect("isolated capacity test");
        let stdout = String::from_utf8(output.stdout).expect("capacity test output");
        assert!(output.status.success(), "{stdout} {}", String::from_utf8_lossy(&output.stderr));
        assert!(stdout.contains("1 passed; 0 failed"), "{stdout}");
        return;
    }
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let admission = dispatch::admit_history(path.to_str().expect("repo text").to_owned())
        .await
        .expect("history admission");
    let (history_entered, history_started) = tokio::sync::oneshot::channel();
    let (release_history, wait_history) = std::sync::mpsc::channel();
    let history = tokio::spawn(async move {
        dispatch::run_history_operation(admission, move |_, _| {
            let _ = history_entered.send(());
            wait_history
                .recv_timeout(Duration::from_secs(60))
                .map_err(|error| invalid(error.to_string()))
        })
        .await
    });
    let (read_entered, read_started) = tokio::sync::oneshot::channel();
    let (release_read, wait_read) = std::sync::mpsc::channel();
    let read = tokio::spawn(async move {
        dispatch::run_git_operation(GitOperationKind::Read, move || {
            let _ = read_entered.send(());
            wait_read
                .recv_timeout(Duration::from_secs(60))
                .map_err(|error| invalid(error.to_string()))
        })
        .await
    });
    let started = tokio::time::timeout(Duration::from_secs(30), async {
        (history_started.await, read_started.await)
    })
    .await;
    let foreground = if matches!(&started, Ok((Ok(()), Ok(())))) {
        Some(
            tokio::time::timeout(
                Duration::from_secs(2),
                dispatch::run_git_operation(GitOperationKind::Read, || Ok(42_u32)),
            )
            .await,
        )
    } else {
        None
    };

    let heavy_foreground = if matches!(&started, Ok((Ok(()), Ok(())))) {
        Some(
            tokio::time::timeout(
                Duration::from_secs(2),
                dispatch::run_git_operation(GitOperationKind::HeavyRead, || Ok(43_u32)),
            )
            .await,
        )
    } else {
        None
    };

    let _ = release_history.send(());
    let _ = release_read.send(());
    let history_result = history.await;
    let read_result = read.await;
    let (history_started, read_started) = started.expect("both held operations must start");
    history_started.expect("history entered");
    read_started.expect("read entered");
    history_result.expect("history task").expect("history operation");
    read_result.expect("read task").expect("read operation");
    assert_eq!(
        foreground.expect("foreground probe").expect("foreground read was starved").expect("read"),
        42,
    );
    assert_eq!(
        heavy_foreground
            .expect("heavy foreground probe")
            .expect("foreground heavy read was starved")
            .expect("heavy read"),
        43,
    );
}

fn git(path: &Path, arguments: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(arguments).output().expect("git");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[tokio::test]
async fn pending_pin_membership_stops_on_index_failure_or_pin_change() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let admission = dispatch::admit_history(path.to_str().expect("repo path").to_owned())
        .await
        .expect("admission");
    let job = PinLayoutJob {
        db: Arc::new(store::open_in_memory().expect("store")),
        entries: Arc::new(Mutex::new(HashMap::new())),
        guard: Arc::new(Mutex::new(())),
        membership: Arc::new(Mutex::new(None)),
        key: "repo".to_owned(),
        token: "snapshot".to_owned(),
        pin: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        cancel: Arc::new(AtomicBool::new(false)),
        pin_cancel: Arc::new(AtomicBool::new(false)),
        failure: Arc::new(Mutex::new(Some(invalid("index failed")))),
        maintenance_only: false,
    };
    assert!(
        pin_membership(&job, &admission)
            .expect_err("failure stops polling")
            .to_string()
            .contains("index failed")
    );
    *job.failure.lock().expect("failure lock") = None;
    job.pin_cancel.store(true, Ordering::Release);
    assert!(matches!(
        pin_membership(&job, &admission).expect_err("pin change stops polling"),
        Error::HistoryIndexCancelled
    ));
}

#[tokio::test]
async fn replacing_an_entry_reports_stale_pin_failure_without_retaining_it() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(|_| {}),
    );
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    service.start(repo.clone(), None, snapshot, admission, false).expect("start");
    settled(&service).await;
    {
        let mut entries = service.entries.lock().expect("entries");
        let entry = entries.values_mut().next().expect("entry");
        entry.cancel.store(true, Ordering::Release);
        entry.pin_workers.insert(
            "0123456789abcdef0123456789abcdef01234567".to_owned(),
            PinWorker {
                cancel: Arc::new(AtomicBool::new(false)),
                handle: std::thread::spawn(|| -> Result<()> { Err(invalid("stale pin failed")) }),
            },
        );
        assert_eq!(entry.pin_workers.len(), 1);
    }
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("retry snapshot");
    let admission = dispatch::admit_history(repo.clone()).await.expect("retry admission");
    let error = service
        .start(repo, None, snapshot, admission, true)
        .expect_err("replacement reports the retired pin failure");
    let reported_failures = usize::from(error.to_string().contains("stale pin failed"));
    assert!(reported_failures >= 1);
    let retired = service.retirement_failures.lock().expect("retired failures");
    assert!(retired.is_empty());
    drop(retired);
    service.0.shutdown().expect("replacement failure was already reported");
}

#[tokio::test(flavor = "multi_thread")]
async fn retired_history_panic_is_returned_once() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(|_| {}),
    );
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, snapshot, admission.clone(), false).expect("initial start");
    settled(&service).await;
    {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        entry.cancel.store(true, Ordering::Release);
        let worker = std::thread::spawn(|| panic!("retired worker panic"));
        let deadline = Instant::now() + RETIREMENT_WAIT;
        while !worker.is_finished() {
            assert!(Instant::now() < deadline, "retired worker never finished");
            std::thread::sleep(JOIN_PENDING_PROBE);
        }
        entry.finished = Arc::new(AtomicBool::new(true));
        entry.worker = Some(worker);
    }
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("replacement snapshot");
    let error = service
        .start(repo, None, snapshot, admission, true)
        .expect_err("retired worker panic is returned from start");
    assert!(error.to_string().contains("retired history worker panicked"));
    assert!(service.retirement_failures.lock().expect("retirement failures").is_empty());
    service.0.shutdown().expect("panic is not returned again");
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_stop_releases_shutdown_lock_while_joining_worker() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(|_| {}),
    );
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo, None, snapshot, admission.clone(), false).expect("initial start");
    settled(&service).await;
    let (worker_stopping, stopping) = std::sync::mpsc::channel();
    let (release_worker, released) = std::sync::mpsc::channel();
    {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_stopping.send(()).expect("worker stopping signal");
            released.recv_timeout(Duration::from_secs(10)).expect("release worker");
            Ok(())
        });
        entry.pin_workers.insert("pin".to_owned(), PinWorker { cancel, handle });
        assert_eq!(entry.pin_workers.len(), 1);
    }
    std::thread::scope(|threads| {
        let (stop_finished, stop_result) = std::sync::mpsc::channel();
        let owner = admission.owner.key().to_owned();
        let stop_service = &service;
        threads.spawn(move || {
            stop_finished.send(stop_service.stop_owner_scope(&owner)).expect("stop result");
        });
        stopping.recv_timeout(Duration::from_secs(10)).expect("worker stopping");
        let shutdown = service.shutdown_lock.try_lock().expect("stop released shutdown lock");
        drop(shutdown);
        assert_eq!(service.retiring.lock().expect("retiring").values().sum::<usize>(), 1);
        let (shutdown_finished, shutdown_result) = std::sync::mpsc::channel();
        let shutdown_service = &service;
        threads.spawn(move || {
            shutdown_finished.send(shutdown_service.0.shutdown()).expect("shutdown result");
        });
        assert!(matches!(
            shutdown_result.recv_timeout(Duration::from_millis(200)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        release_worker.send(()).expect("release worker");
        stop_result.recv_timeout(Duration::from_secs(10)).expect("owner stop").expect("joined");
        shutdown_result
            .recv_timeout(Duration::from_secs(10))
            .expect("shutdown waits")
            .expect("shutdown");
    });
    assert!(service.retiring.lock().expect("retiring").is_empty());
    service.0.shutdown().expect("subsequent shutdown");
}

#[tokio::test]
async fn owner_stop_does_not_wait_for_a_prefix_related_retirement() {
    let service = HistoryIndexService::new(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    );
    service.retiring.lock().expect("retiring registry").insert("foobar".to_owned(), 1);
    let (finished, result) = std::sync::mpsc::channel();
    let stop_service = &service;
    let stop = std::thread::scope(|threads| {
        threads.spawn(move || finished.send(stop_service.wait_retiring(Some("foo"))));
        let result = result.recv_timeout(UNRELATED_RETIREMENT_WAIT);
        service.retiring.lock().expect("retiring registry").clear();
        service.retirement_ready.notify_all();
        result
    });
    assert!(matches!(stop, Ok(Ok(()))), "unrelated retirement blocked owner stop");
}

#[tokio::test(flavor = "multi_thread")]
async fn live_history_read_proceeds_while_evicted_pin_worker_stops() {
    retired_worker_blocks_stop_until_joined(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retired_start_join_allows_concurrent_shutdown_to_advance() {
    retired_worker_blocks_stop_until_joined(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn same_key_start_does_not_hold_shutdown_during_retired_join() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let service = FixtureService::with_progress(
        Arc::new(store::open_in_memory().expect("store")),
        Arc::new(|_| {}),
    );
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, snapshot, admission.clone(), false).expect("initial start");
    settled(&service).await;
    let (worker_stopping, stopping) = std::sync::mpsc::channel();
    let (release_worker, released) = std::sync::mpsc::channel();
    let store_key = {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        entry.cancel.store(true, Ordering::Release);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_stopping.send(()).expect("worker stopping signal");
            released.recv_timeout(RETIREMENT_WAIT).expect("release worker");
            Err(invalid("same-key retirement failed"))
        });
        entry.pin_workers.insert("pin".to_owned(), PinWorker { cancel, handle });
        assert_eq!(entry.pin_workers.len(), 1);
        entry.store_key.clone()
    };
    let first = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("first replacement");
    let second = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("second replacement");
    std::thread::scope(|threads| {
        let (first_finished, first_result) = std::sync::mpsc::channel();
        let first_repo = repo.clone();
        let first_admission = admission.clone();
        let first_service = &service;
        threads.spawn(move || {
            first_finished
                .send(first_service.start(first_repo, None, first, first_admission, true))
                .expect("first start result");
        });
        stopping.recv_timeout(RETIREMENT_WAIT).expect("retired worker stopping");
        let guard = service.pin_guard(&store_key).expect("pin guard");
        let available = guard.try_lock().is_ok();
        assert_eq!(service.retiring.lock().expect("retiring").values().sum::<usize>(), 1);
        let (second_finished, second_result) = std::sync::mpsc::channel();
        let second_repo = repo.clone();
        let second_admission = admission.clone();
        let second_service = &service;
        threads.spawn(move || {
            second_finished
                .send(second_service.start(second_repo, None, second, second_admission, true))
                .expect("second start result");
        });
        let (shutdown_finished, shutdown_result) = std::sync::mpsc::channel();
        let shutdown_service = &service;
        threads.spawn(move || {
            shutdown_finished.send(shutdown_service.0.shutdown()).expect("shutdown result");
        });
        let deadline = Instant::now() + SHUTDOWN_ADVANCE_WAIT;
        while !service.stopped.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let shutdown_advanced = service.stopped.load(Ordering::Acquire);
        release_worker.send(()).expect("release retired worker");
        let first_outcome = first_result.recv_timeout(RETIREMENT_WAIT).expect("first start");
        let _second_outcome = second_result.recv_timeout(RETIREMENT_WAIT).expect("second start");
        shutdown_result.recv_timeout(RETIREMENT_WAIT).expect("shutdown waited").expect("shutdown");
        assert!(available, "start held the store pin guard during retired join");
        assert!(shutdown_advanced, "same-key start held shutdown during retired join");
        assert!(
            first_outcome
                .expect_err("retired failure surfaced during replacement")
                .to_string()
                .contains("same-key retirement failed")
        );
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn corrupt_status_keeps_retired_workers_registered() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let db = Arc::new(store::open_in_memory().expect("store"));
    let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, snapshot, admission.clone(), false).expect("initial start");
    settled(&service).await;
    let (worker_stopping, stopping) = std::sync::mpsc::channel();
    let (release_worker, released) = std::sync::mpsc::channel();
    let store_key = {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        entry.cancel.store(true, Ordering::Release);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_stopping.send(()).expect("worker stopping signal");
            released.recv_timeout(RETIREMENT_WAIT).expect("release worker");
            Err(invalid("failed replacement retired pin failed"))
        });
        entry.pin_workers.insert("pin".to_owned(), PinWorker { cancel, handle });
        assert_eq!(entry.pin_workers.len(), 1);
        entry.store_key.clone()
    };
    store::corrupt_commit_index_status_for_test(&db, &store_key).expect("corrupt status");
    let replacement = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("replacement snapshot");
    let error = service.start(repo, None, replacement, admission, true).expect_err("bad status");
    assert!(error.to_string().contains("commit_index"));
    assert_eq!(service.entries.lock().expect("entries").len(), 1);
    std::thread::scope(|threads| {
        let (shutdown_finished, shutdown_result) = std::sync::mpsc::channel();
        let shutdown_service = &service;
        threads.spawn(move || {
            shutdown_finished.send(shutdown_service.0.shutdown()).expect("shutdown result");
        });
        stopping.recv_timeout(RETIREMENT_WAIT).expect("worker joined");
        assert!(matches!(
            shutdown_result.recv_timeout(JOIN_PENDING_PROBE),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        release_worker.send(()).expect("release worker");
        let shutdown_error = shutdown_result
            .recv_timeout(RETIREMENT_WAIT)
            .expect("shutdown joined")
            .expect_err("retired failure reported");
        assert!(shutdown_error.to_string().contains("failed replacement retired pin failed"));
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn poisoned_retirement_registry_cancels_replacement_worker() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let db = Arc::new(store::open_in_memory().expect("store"));
    let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, snapshot, admission.clone(), false).expect("initial start");
    settled(&service).await;
    {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        entry.cancel.store(true, Ordering::Release);
    }
    let db_references = Arc::strong_count(&db);
    std::thread::scope(|threads| {
        threads
            .spawn(|| {
                let _registry = service.retiring.lock().expect("retirement registry");
                panic!("poison retirement registry");
            })
            .join()
            .expect_err("registry poisoned");
    });
    let replacement =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("replacement");
    let error =
        service.start(repo, None, replacement, admission, true).expect_err("registry error");
    assert!(error.to_string().contains("retired worker registry poisoned"));
    assert_eq!(service.entries.lock().expect("entries").len(), 1);
    assert_eq!(Arc::strong_count(&db), db_references);
}

async fn retired_worker_blocks_stop_until_joined(shutdown: bool) {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let db = Arc::new(store::open_in_memory().expect("store"));
    let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let (live_snapshot, victim_key) = {
        let mut entries = service.entries.lock().expect("entries");
        for index in 0..MAX_ENTRIES {
            let key = format!("seed-key-{index}");
            let snapshot = format!("seed-snapshot-{index}");
            entries.insert(
                (admission.owner.key().to_owned(), key.clone()),
                Entry {
                    canonical_repo: path.clone(),
                    authority: admission.clone(),
                    repo: repo.clone(),
                    snapshot,
                    refs: Vec::new(),
                    store_key: key,
                    cancel: Arc::new(AtomicBool::new(false)),
                    worker: None,
                    finished: Arc::new(AtomicBool::new(true)),
                    total: Arc::new(AtomicU64::new(UNKNOWN_TOTAL)),
                    failure: Arc::new(Mutex::new(None)),
                    membership: Arc::new(Mutex::new(None)),
                    preferred_pin: None,
                    requested_pin: None,
                    pin_failure: None,
                    pin_workers: HashMap::new(),
                    retired_pin_workers: Vec::new(),
                    pin_guard: Arc::new(Mutex::new(())),
                },
            );
        }
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert!(entries.len() > 1);
        let victim = entries.keys().next().expect("victim").clone();
        let live = entries
            .iter()
            .find(|(key, _)| *key != &victim)
            .map(|(_, entry)| (entry.store_key.clone(), entry.snapshot.clone()))
            .expect("live entry");
        (live, victim)
    };
    store::begin_commit_index(&db, &live_snapshot.0, &live_snapshot.1).expect("live metadata");
    let (worker_stopping, stopping) = std::sync::mpsc::channel();
    let (release_worker, released) = std::sync::mpsc::channel();
    {
        let mut entries = service.entries.lock().expect("entries");
        let victim = entries.get_mut(&victim_key).expect("victim entry");
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_stopping.send(()).expect("worker stopping signal");
            released.recv_timeout(Duration::from_secs(10)).expect("release worker");
            Err(invalid("retired pin failed after cancellation"))
        });
        victim.pin_workers.insert("pin".to_owned(), PinWorker { cancel, handle });
        assert_eq!(victim.pin_workers.len(), 1);
    }
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let (started, start_result) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        let start_repo = repo.clone();
        let start_admission = admission.clone();
        let start_service = &service;
        threads.spawn(move || {
            let result = start_service.start(start_repo, None, snapshot, start_admission, false);
            started.send(result).expect("start result");
        });
        stopping.recv_timeout(Duration::from_secs(10)).expect("evicted worker stopping");
        let retiring_count =
            service.retiring.lock().expect("retiring entries").values().sum::<usize>();
        let shutdown_unlocked = service.shutdown_lock.try_lock().map(drop).is_ok();
        let (read_finished, read_result) = std::sync::mpsc::channel();
        let read_admission = admission.clone();
        let read_service = &service;
        let read_snapshot = &live_snapshot.1;
        threads.spawn(move || {
            let result = read_service.0.range(&read_admission, read_snapshot, 0, 1, None);
            read_finished.send(result).expect("read result");
        });
        let result = read_result.recv_timeout(Duration::from_secs(2));
        let range = result.expect("live read waited for evicted pin worker").expect("live range");
        assert_eq!(range.snapshot, live_snapshot.1);
        let (stop_finished, stop_result) = std::sync::mpsc::channel();
        let stop_service = &service;
        let stop_scope = admission.owner.key().to_owned();
        threads.spawn(move || {
            let result = if shutdown {
                stop_service.0.shutdown()
            } else {
                stop_service.stop_owner_scope(&stop_scope)
            };
            stop_finished.send(result).expect("stop result");
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        if shutdown {
            while !service.stopped.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::yield_now();
            }
        }
        let shutdown_advanced = !shutdown || service.stopped.load(Ordering::Acquire);
        let stop_waited = matches!(
            stop_result.recv_timeout(Duration::from_millis(200)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        release_worker.send(()).expect("release evicted worker");
        let start_outcome =
            start_result.recv_timeout(Duration::from_secs(10)).expect("replacement start");
        stop_result
            .recv_timeout(Duration::from_secs(10))
            .expect("retired worker joined")
            .expect("stop");
        assert_eq!(retiring_count, 1);
        assert!(shutdown_unlocked, "start held shutdown lock during retired join");
        assert!(shutdown_advanced, "shutdown could not advance during retired join");
        assert!(stop_waited, "stop returned before retired worker joined");
        assert!(
            start_outcome
                .expect_err("retired failure surfaced during replacement")
                .to_string()
                .contains("retired pin failed after cancellation")
        );
    });
    service.0.shutdown().expect("subsequent shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn unpinned_replacement_waits_for_retired_pin_before_reindexing() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let db = Arc::new(store::open_in_memory().expect("store"));
    let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    service.start(repo.clone(), None, snapshot, admission.clone(), false).expect("initial start");
    settled(&service).await;
    let (worker_stopping, stopping) = std::sync::mpsc::channel();
    let (release_worker, released) = std::sync::mpsc::channel();
    let (key, token) = {
        let mut entries = service.entries.lock().expect("entries");
        assert_eq!(entries.len(), 1);
        let entry = entries.values_mut().next().expect("entry");
        assert!(entry.preferred_pin.is_none());
        entry.cancel.store(true, Ordering::Release);
        let key = entry.store_key.clone();
        let token = entry.snapshot.clone();
        let worker_db = Arc::clone(&db);
        let worker_key = key.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || -> Result<()> {
            while !worker_cancel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            worker_stopping.send(()).expect("worker stopping signal");
            released.recv_timeout(Duration::from_secs(10)).expect("release worker");
            let status =
                store::get_commit_index_status(&worker_db, &worker_key)?.expect("retired metadata");
            if status.snapshot != "stale-token" {
                return Err(invalid("new index evicted retired pin metadata"));
            }
            Err(Error::HistoryIndexCancelled)
        });
        entry.pin_workers.insert("pin".to_owned(), PinWorker { cancel, handle });
        assert_eq!(entry.pin_workers.len(), 1);
        (key, token)
    };
    store::begin_commit_index(&db, &key, "stale-token").expect("stale metadata");
    let replacement =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("replacement");
    assert_eq!(replacement.identity(), token);
    let (started, start_result) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        let start_service = &service;
        threads.spawn(move || {
            started
                .send(start_service.start(repo, None, replacement, admission, true))
                .expect("replacement result");
        });
        stopping.recv_timeout(Duration::from_secs(10)).expect("retired pin stopping");
        std::thread::sleep(Duration::from_millis(200));
        let status = store::get_commit_index_status(&db, &key).expect("status").expect("metadata");
        let before_release = status.snapshot.clone();
        release_worker.send(()).expect("release retired pin");
        assert_eq!(before_release, "stale-token");
        start_result
            .recv_timeout(Duration::from_secs(10))
            .expect("replacement start")
            .expect("start");
    });
    settled(&service).await;
    let resumed = store::get_commit_index_status(&db, &key)
        .expect("resumed status")
        .expect("resumed metadata");
    assert_eq!(resumed.snapshot, token);
    service.0.shutdown().expect("cancelled retirement does not fail shutdown");
}

async fn settled(service: &FixtureService) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let finished = {
            let entries = service.entries.lock().expect("entries");
            assert!(!entries.is_empty());
            entries.values().all(|entry| entry.worker.as_ref().is_none_or(JoinHandle::is_finished))
        };
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "index worker did not finish");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn failed_worker_latches_until_explicit_retry_and_resumes_nonempty_rows() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Index fixture"]);
    git(&path, &["config", "user.email", "index@example.test"]);
    for message in ["one", "two", "three"] {
        git(&path, &["commit", "--allow-empty", "-m", message]);
    }
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo text").to_owned();
    let database = tempfile::tempdir().expect("store directory");
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).expect("store"));
    let deliveries = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&deliveries);
    let service = FixtureService::with_progress(
        db,
        Arc::new(move |progress| {
            assert_eq!(progress.total_count, Some(3));
            if progress.indexed_count > 0 && observed.load(Ordering::SeqCst) == 0 {
                observed.fetch_add(1, Ordering::SeqCst);
                panic!("injected progress delivery failure after durable append");
            }
            if progress.is_complete {
                observed.fetch_add(1, Ordering::SeqCst);
            }
        }),
    );
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let token = snapshot.identity().to_owned();
    let mut expected = Vec::new();
    let population = git_engine::stream_commit_history(
        &snapshot,
        BATCH_SIZE,
        || Ok(()),
        |_, nodes| {
            expected.extend_from_slice(nodes);
            Ok(())
        },
    )
    .expect("uninterrupted history");
    assert_eq!(population, 3);
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    service.start(repo.clone(), None, snapshot, admission, false).expect("start");
    settled(&service).await;
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let failure = service.progress(&repo, &token).expect_err("poll latched failure");
    assert!(failure.to_string().contains("Git command worker did not complete"));
    for _ in 0..3 {
        let snapshot =
            git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
        let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
        let error = service
            .start(repo.clone(), None, snapshot, admission, false)
            .expect_err("latched failure");
        assert!(error.to_string().contains("Git command worker did not complete"));
    }
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("retry snapshot");
    let admission = dispatch::admit_history(repo.clone()).await.expect("retry admission");
    let partial =
        service.start(repo.clone(), None, snapshot, admission, true).expect("explicit retry");
    assert_eq!(partial.indexed_count, population);
    assert!(!partial.is_complete);
    settled(&service).await;
    let range = service.range(&repo, &token, 0, 10).expect("completed range");
    assert!(range.is_complete);
    assert_eq!(range.nodes.len(), 3);
    assert_eq!(range.indexed_count, population);
    assert_eq!(
        serde_json::to_value(&range.nodes).expect("actual"),
        serde_json::to_value(&expected).expect("expected")
    );
    assert_eq!(deliveries.load(Ordering::SeqCst), 2);
    let key = service
        .entries
        .lock()
        .expect("entries")
        .values()
        .next()
        .expect("index entry")
        .store_key
        .clone();
    service.shutdown();

    let prefix_directory = tempfile::tempdir().expect("prefix store directory");
    let prefix_db = Arc::new(
        store::open_or_create(&prefix_directory.path().join("state.redb")).expect("prefix store"),
    );
    store::begin_commit_index(&prefix_db, &key, &token).expect("prefix begin");
    let prefix_layout = git_engine::layout_commits(&expected[..1], None);
    let prefix = store::append_indexed_commits(
        &prefix_db,
        &key,
        &token,
        0,
        &expected[..1],
        &prefix_layout,
        &[],
    )
    .expect("persist one of three");
    assert_eq!(prefix.indexed_count, 1);
    let prefix_service = FixtureService::with_progress(prefix_db, Arc::new(|_| {}));
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("prefix snapshot");
    let admission = dispatch::admit_history(repo.clone()).await.expect("prefix admission");
    let resumed = prefix_service
        .start(repo.clone(), None, snapshot, admission, false)
        .expect("resume prefix");
    assert_eq!(resumed.indexed_count, 1);
    assert!(!resumed.is_complete);
    settled(&prefix_service).await;
    let range = prefix_service.range(&repo, &token, 0, 10).expect("prefix completed range");
    assert!(range.is_complete);
    assert_eq!(range.indexed_count, population);
    assert_eq!(range.nodes.len(), 3);
    assert_eq!(
        serde_json::to_value(&range.nodes).expect("prefix actual"),
        serde_json::to_value(&expected).expect("uninterrupted expected")
    );
    prefix_service.shutdown();

    let pending_directory = tempfile::tempdir().expect("pending store directory");
    let pending_db = Arc::new(
        store::open_or_create(&pending_directory.path().join("state.redb")).expect("pending store"),
    );
    store::begin_commit_index(&pending_db, &key, "old-snapshot").expect("old begin");
    let pending_layout = git_engine::layout_commits(&expected, None);
    store::append_indexed_commits(
        &pending_db,
        &key,
        "old-snapshot",
        0,
        &expected,
        &pending_layout,
        &[],
    )
    .expect("old rows");
    store::finish_commit_index(&pending_db, &key, "old-snapshot").expect("old finish");
    let pending_service =
        Arc::new(FixtureService::with_progress(Arc::clone(&pending_db), Arc::new(|_| {})));
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("pending snapshot");
    let admission = dispatch::admit_history(repo.clone()).await.expect("pending admission");
    let write = pending_db.begin_write().expect("hold writer during initialization");
    let (sent, received) = std::sync::mpsc::channel();
    let starting_service = Arc::clone(&pending_service);
    let starting_repo = repo.clone();
    let starter = std::thread::spawn(move || {
        let result = starting_service.start(starting_repo, None, snapshot, admission, false);
        sent.send(result).expect("send initial status");
    });
    let initial = received.recv_timeout(Duration::from_secs(2));
    if initial.is_err() {
        drop(write);
        starter.join().expect("starter cleanup");
        panic!("status waited for the background initialization writer");
    }
    let initial = initial.expect("initial result").expect("initial status");
    assert_eq!(initial.indexed_count, 0);
    assert_eq!(initial.total_count, None);
    assert!(!initial.is_complete);
    assert_eq!(initial.snapshot, token);
    let pending = pending_service.progress(&repo, &token).expect("pending poll");
    assert_eq!(pending.indexed_count, 0);
    assert_eq!(pending.snapshot, token);
    assert_eq!(pending.total_count, None);
    assert!(!pending.is_complete);
    assert!(pending_service.progress(&repo, "old-snapshot").is_err());
    assert!(pending_service.range(&repo, "old-snapshot", 0, 1).is_err());
    assert!(pending_service.range(&repo, &token, 0, 1).is_err());
    assert!(
        !pending_service
            .entries
            .lock()
            .expect("entries")
            .values()
            .find(|entry| entry.store_key == key)
            .expect("pending entry")
            .cancel
            .load(Ordering::Acquire)
    );
    drop(write);
    starter.join().expect("starter");
    settled(&pending_service).await;
    let range = pending_service.range(&repo, &token, 0, 10).expect("initialized range");
    assert!(range.is_complete);
    assert_eq!(
        serde_json::to_value(range.nodes).expect("actual"),
        serde_json::to_value(expected).expect("expected")
    );
    git(&path, &["commit", "--allow-empty", "-m", "after snapshot"]);
    let changed_snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("changed snapshot");
    assert_ne!(changed_snapshot.identity(), token);
    let completed = pending_service.progress(&repo, &token).expect("completed status");
    assert_eq!(completed.snapshot, token);
    assert!(completed.is_complete);
    assert_eq!(completed.total_count, Some(population));
    assert_eq!(completed.indexed_count, population);
    assert!(pending_service.progress(&repo, changed_snapshot.identity()).is_err());
    let other_repo = tempfile::tempdir().expect("other repository");
    assert!(
        pending_service
            .progress(other_repo.path().to_str().expect("other repo text"), &token)
            .is_err()
    );
    store::begin_commit_index(&pending_db, &key, "replacement").expect("replace metadata");
    let mismatch = pending_service.progress(&repo, &token).expect_err("mismatched metadata");
    assert!(mismatch.to_string().contains("metadata missing"));
    pending_service.shutdown();
    assert!(matches!(
        pending_service.progress(&repo, &token).expect_err("stopped polling"),
        Error::HistoryIndexServiceStopped
    ));
}

#[tokio::test]
async fn snapshot_progress_reports_cached_total_cancellation_and_missing_metadata() {
    let root = tempfile::tempdir().expect("repo directory");
    let canonical_repo = root.path().canonicalize().expect("canonical repo");
    git(&canonical_repo, &["init", "-b", "main"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&canonical_repo).unwrap(),
        &canonical_repo,
        dispatch::GrantSource::UserDialog,
    )
    .unwrap();
    let repo = canonical_repo.to_str().expect("repo text").to_owned();
    let database = tempfile::tempdir().expect("store directory");
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).expect("store"));
    let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let token = "cached-snapshot";
    let key = "cached-key";
    let cancel = Arc::new(AtomicBool::new(false));
    let pin_guard = Arc::new(Mutex::new(()));
    let authority = dispatch::admit_history(repo.clone()).await.unwrap();
    service.entries.lock().expect("entries").insert(
        (HistoryOwner::in_process().key().to_owned(), key.to_owned()),
        Entry {
            authority,
            canonical_repo,
            repo: repo.clone(),
            snapshot: token.to_owned(),
            refs: Vec::new(),
            store_key: key.to_owned(),
            cancel: Arc::clone(&cancel),
            worker: None,
            finished: Arc::new(AtomicBool::new(true)),
            total: Arc::new(AtomicU64::new(7)),
            failure: Arc::new(Mutex::new(None)),
            membership: Arc::new(Mutex::new(None)),
            preferred_pin: None,
            requested_pin: None,
            pin_failure: None,
            pin_workers: HashMap::new(),
            retired_pin_workers: Vec::new(),
            pin_guard: Arc::clone(&pin_guard),
        },
    );
    assert!(
        service
            .progress(&repo, token)
            .expect_err("missing metadata")
            .to_string()
            .contains("metadata missing")
    );
    store::begin_commit_index(&db, key, token).expect("begin metadata");
    let progress = service.progress(&repo, token).expect("cached status");
    assert_eq!(progress.snapshot, token);
    assert_eq!(progress.total_count, Some(7));
    assert_eq!(progress.indexed_count, 0);
    assert!(!progress.is_complete);
    let admission = dispatch::admit(&repo).expect("pinned admission");
    let held = pin_guard.lock().expect("held eviction");
    let pending = std::thread::scope(|threads| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let service_ref = &service.0;
        let admission_ref = &admission;
        threads.spawn(move || {
            let result = service_ref.range(
                admission_ref,
                token,
                0,
                1,
                Some("0123456789abcdef0123456789abcdef01234567"),
            );
            sender.send(result).expect("send pinned result");
        });
        let result = receiver.recv_timeout(Duration::from_secs(2));
        drop(held);
        result
    })
    .expect("pin change did not block on eviction")
    .expect("pending range");
    assert!(pending.layout_pending);
    let (release, waiting) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || -> Result<()> {
        waiting.recv().expect("release retired worker");
        Err(invalid("retired pin worker failed"))
    });
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        release.send(()).expect("release worker");
    });
    let failure = {
        let mut entries = service.entries.lock().expect("entries");
        let entry = entries.values_mut().next().expect("entry");
        entry
            .retired_pin_workers
            .push(PinWorker { cancel: Arc::new(AtomicBool::new(false)), handle: worker });
        assert_eq!(entry.retired_pin_workers.len(), 1);
        join_pin_workers(entry).expect_err("real retired worker failure must be retained")
    };
    releaser.join().expect("releaser");
    assert!(failure.to_string().contains("retired pin worker failed"));
    cancel.store(true, Ordering::Release);
    assert!(matches!(
        service.progress(&repo, token).expect_err("cancelled snapshot"),
        Error::HistoryIndexCancelled
    ));
    service.shutdown();
}

#[tokio::test]
async fn full_solo_full_history_indexes_remain_isolated_across_warm_database_reopen() {
    let root = tempfile::tempdir().expect("repository directory");
    let path = root.path().canonicalize().expect("canonical repository");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Filter fixture"]);
    git(&path, &["config", "user.email", "filter@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "shared root"]);
    git(&path, &["branch", "side"]);
    git(&path, &["commit", "--allow-empty", "-m", "main one"]);
    git(&path, &["commit", "--allow-empty", "-m", "main two"]);
    git(&path, &["checkout", "side"]);
    git(&path, &["commit", "--allow-empty", "-m", "side exclusive"]);
    git(&path, &["checkout", "main"]);
    let oid = |revision: &str| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&path)
            .args(["rev-parse", "--verify", revision])
            .output()
            .expect("fixture commit");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let sha = String::from_utf8(output.stdout).expect("fixture SHA text").trim().to_owned();
        assert_eq!(sha.len(), 40);
        assert!(sha.bytes().all(|byte| byte.is_ascii_hexdigit()));
        sha
    };
    let shared = oid("main~2");
    let exclusive = oid("side");
    let solo_expected =
        std::collections::BTreeSet::from([shared.clone(), oid("main~1"), oid("main")]);
    let mut full_expected = solo_expected.clone();
    assert!(full_expected.insert(exclusive.clone()));
    assert_eq!(solo_expected.len(), 3);
    assert_eq!(full_expected.len(), 4);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant repository");
    let repo = path.to_str().expect("repository text").to_owned();
    let solo =
        GraphSeedFilter { hidden_refs: vec![], solo_ref: Some("refs/heads/main".to_owned()) };
    let database = tempfile::tempdir().expect("store directory");
    let database_path = database.path().join("state.redb");
    let mut prior_namespaces: std::collections::BTreeMap<String, (String, u64)> =
        std::collections::BTreeMap::new();
    let mut expected_full_token: Option<String> = None;
    let mut expected_solo_token: Option<String> = None;
    for reopened in [false, true] {
        let db = Arc::new(store::open_or_create(&database_path).expect("open durable store"));
        let service = FixtureService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
        if reopened {
            assert_eq!(prior_namespaces.len(), 2);
            for (key, (token, population)) in &prior_namespaces {
                let durable = store::get_commit_index_status(&db, key)
                    .expect("read retained namespace")
                    .expect("retained metadata");
                assert_eq!(&durable.snapshot, token);
                assert_eq!(&durable.indexed_count, population);
                assert!(durable.is_complete);
                assert!(service.range(&repo, token, 0, 10).is_err());
            }
        }
        for (step, filter) in [None, Some(solo.clone()), None].into_iter().enumerate() {
            let is_solo = filter.is_some();
            let expected = if is_solo { &solo_expected } else { &full_expected };
            let snapshot =
                git_engine::capture_commit_history_snapshot(&repo, filter.as_ref(), || Ok(()))
                    .expect("filtered snapshot");
            let token = snapshot.identity().to_owned();
            let retained =
                if is_solo { &mut expected_solo_token } else { &mut expected_full_token };
            if let Some(previous) = retained.as_ref() {
                assert_eq!(&token, previous);
            } else {
                *retained = Some(token.clone());
            }
            let admission = dispatch::admit_history(repo.clone()).await.expect("history admission");
            let initial = service
                .start(repo.clone(), filter, snapshot, admission, false)
                .expect("start selected history");
            assert_eq!(initial.snapshot, token);
            if reopened || step == 2 {
                assert!(initial.is_complete, "warm rows must be immediately reusable");
                assert_eq!(initial.indexed_count, expected.len() as u64);
            }
            assert!(!service.entries.lock().expect("entries").is_empty());
            settled(&service).await;
            let progress = service.progress(&repo, &token).expect("selected progress");
            assert!(progress.is_complete);
            assert_eq!(progress.indexed_count, expected.len() as u64);
            let range = service.range(&repo, &token, 0, 10).expect("selected range");
            assert_eq!(range.snapshot, token);
            assert!(range.is_complete);
            assert_eq!(range.nodes.len(), expected.len());
            let actual: std::collections::BTreeSet<_> =
                range.nodes.iter().map(|node| node.sha.clone()).collect();
            assert_eq!(&actual, expected);
            assert!(actual.contains(&shared));
            assert_eq!(actual.contains(&exclusive), !is_solo);
            let position = service
                .position(&repo, &token, &exclusive, || Ok(()))
                .expect("snapshot scoped position");
            assert_eq!(position.is_some(), !is_solo);
        }
        assert_ne!(expected_full_token, expected_solo_token);
        let namespaces: std::collections::BTreeMap<_, _> = {
            let entries = service.entries.lock().expect("retained entries");
            assert_eq!(entries.len(), 2);
            entries
                .values()
                .map(|entry| {
                    let status = store::get_commit_index_status(&db, &entry.store_key)
                        .expect("namespace status")
                        .expect("namespace metadata");
                    assert_eq!(status.snapshot, entry.snapshot);
                    assert!(status.is_complete);
                    (entry.store_key.clone(), (entry.snapshot.clone(), status.indexed_count))
                })
                .collect()
        };
        assert_eq!(namespaces.len(), 2);
        if reopened {
            assert_eq!(namespaces, prior_namespaces);
        }
        prior_namespaces = namespaces;
        service.shutdown();
        drop(service);
        drop(db);
    }
}

struct FixtureService(HistoryIndexService);
impl std::ops::Deref for FixtureService {
    type Target = HistoryIndexService;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl FixtureService {
    fn with_progress(
        db: Arc<store::StoreHandle>,
        progress: Arc<dyn Fn(IndexProgress) + Send + Sync>,
    ) -> Self {
        Self(HistoryIndexService::new(
            db,
            dispatch::scope(),
            dispatch::scheduler(),
            tokio::runtime::Handle::current(),
            Arc::new(move |value| {
                progress(value);
                Ok(())
            }),
        ))
    }
    fn start(
        &self,
        repo: String,
        filter: Option<GraphSeedFilter>,
        snapshot: git_engine::CommitHistorySnapshot,
        admission: HistoryAdmission,
        retry_failed: bool,
    ) -> Result<HistoryIndexStatus> {
        self.0.start_snapshot(repo, filter, snapshot, admission, retry_failed)
    }
    fn progress(&self, repo: &str, snapshot: &str) -> Result<HistoryIndexStatus> {
        let admission = dispatch::admit(repo)?;
        self.0.progress(&admission, snapshot)
    }
    fn range(&self, repo: &str, snapshot: &str, start: u64, count: u32) -> Result<CommitRange> {
        let admission = dispatch::admit(repo)?;
        self.0.range(&admission, snapshot, start, count, None)
    }
    fn position<C>(
        &self,
        repo: &str,
        snapshot: &str,
        sha: &str,
        checkpoint: C,
    ) -> Result<Option<u64>>
    where
        C: FnMut() -> Result<()>,
    {
        self.0.position(&dispatch::admit(repo)?, snapshot, sha, checkpoint)
    }
    fn shutdown(&self) {
        self.0.shutdown().expect("joined service shutdown");
    }
}
mod dispatch {
    use super::*;
    pub use crate::jobs::GitOperationKind;
    pub use crate::repository_scope::{GrantSource, repository_identity_from_directory};
    pub fn scope() -> Arc<RepositoryScope> {
        static SCOPE: std::sync::OnceLock<Arc<RepositoryScope>> = std::sync::OnceLock::new();
        SCOPE.get_or_init(|| Arc::new(RepositoryScope::default())).clone()
    }
    pub fn scheduler() -> GitScheduler {
        static SCHEDULER: std::sync::OnceLock<GitScheduler> = std::sync::OnceLock::new();
        SCHEDULER.get_or_init(|| GitScheduler::new(Default::default()).expect("scheduler")).clone()
    }
    pub fn grant_repository_identity(
        identity: shared_types::RepositoryIdentity,
        path: &Path,
        grant: GrantSource,
    ) -> Result<()> {
        scope().grant_repository_identity(identity, path, grant)
    }
    pub fn admit(repo: &str) -> Result<HistoryAdmission> {
        let scope = scope();
        let admission = Arc::new(scope.admit(Path::new(repo))?);
        HistoryAdmission::new(scope, admission, HistoryOwner::in_process())
    }
    pub async fn admit_history(repo: String) -> Result<HistoryAdmission> {
        admit(&repo)
    }
    pub async fn run_history_operation<F>(admission: HistoryAdmission, operation: F) -> Result<()>
    where
        F: FnOnce(&HistoryAdmission, &JobContext) -> Result<()> + Send + 'static,
    {
        let cancel = AtomicBool::new(false);
        super::super::run_history_operation(
            &scheduler(),
            GitOperationKind::BackgroundRead,
            admission,
            &cancel,
            operation,
        )
        .await
    }
    pub async fn run_git_operation<T, F>(kind: GitOperationKind, operation: F) -> Result<T>
    where
        T: serde::Serialize + Clone + Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        scheduler()
            .run(
                kind,
                None,
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| operation(),
            )
            .await
    }
}

#[tokio::test]
async fn revoked_worker_is_owned_until_join_and_cannot_publish_held_population() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    for message in ["one", "two", "three"] {
        git(&path, &["commit", "--allow-empty", "-m", message]);
    }
    let scope = Arc::new(RepositoryScope::default());
    let identity = crate::repository_scope::repository_identity_from_directory(&path).unwrap();
    scope
        .grant_repository_identity(
            identity.clone(),
            &path,
            crate::repository_scope::GrantSource::UserDialog,
        )
        .unwrap();
    let admitted = HistoryAdmission::new(
        scope.clone(),
        Arc::new(scope.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let database = tempfile::tempdir().unwrap();
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).unwrap());
    let (entered, started) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let deliveries = Arc::new(AtomicUsize::new(0));
    let observed = deliveries.clone();
    let service = Arc::new(HistoryIndexService::new(
        db.clone(),
        scope.clone(),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(move |progress| {
            assert_eq!(progress.total_count, Some(3));
            assert_eq!(progress.indexed_count, 0);
            observed.fetch_add(1, Ordering::SeqCst);
            if let Some(entered) = entered.lock().unwrap().take() {
                entered.send(()).unwrap();
                wait.lock().unwrap().recv_timeout(Duration::from_secs(20)).unwrap();
            }
            Ok(())
        }),
    ));
    let repo = path.to_str().unwrap().to_owned();
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || admitted.checkpoint()).unwrap();
    let token = snapshot.identity().to_owned();
    service.start_admitted_history(repo, None, admitted.clone(), false).unwrap();
    tokio::time::timeout(Duration::from_secs(10), started).await.unwrap().unwrap();
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let key = {
        let entries = service.entries.lock().unwrap();
        assert_eq!(entries.len(), 1);
        entries.values().next().unwrap().store_key.clone()
    };
    assert_eq!(store::get_commit_index_status(&db, &key).unwrap().unwrap().indexed_count, 0);
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    let weak = Arc::downgrade(&service);
    let finishing = service.clone();
    let mut joined = tokio::task::spawn_blocking(move || finishing.shutdown());
    drop(service);
    assert!(tokio::time::timeout(Duration::from_millis(50), &mut joined).await.is_err());
    assert!(weak.upgrade().is_some());
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), joined).await.unwrap().unwrap().unwrap();
    assert!(weak.upgrade().is_none());
    let status = store::get_commit_index_status(&db, &key).unwrap().unwrap();
    assert_eq!(status.snapshot, token);
    assert_eq!(status.indexed_count, 0);
    assert!(!status.is_complete);
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_history_worker_retires_after_blocking_index_operation_finishes() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    for message in ["one", "two", "three"] {
        git(&path, &["commit", "--allow-empty", "-m", message]);
    }
    let scope = Arc::new(RepositoryScope::default());
    let identity = crate::repository_scope::repository_identity_from_directory(&path)
        .expect("repository identity");
    scope
        .grant_repository_identity(
            identity,
            &path,
            crate::repository_scope::GrantSource::UserDialog,
        )
        .expect("grant");
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        Arc::new(scope.admit(&path).expect("admission")),
        HistoryOwner::in_process(),
    )
    .expect("history admission");
    let db = Arc::new(store::open_in_memory().expect("store"));
    let (entered, started) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let (release, released) = std::sync::mpsc::channel();
    let released = Mutex::new(released);
    let operation_finished = Arc::new(AtomicBool::new(false));
    let observed_finished = Arc::clone(&operation_finished);
    let service = Arc::new(HistoryIndexService::new(
        Arc::clone(&db),
        scope,
        GitScheduler::new(Default::default()).expect("scheduler"),
        tokio::runtime::Handle::current(),
        Arc::new(move |progress| {
            if progress.indexed_count > 0
                && !progress.is_complete
                && let Some(entered) = entered.lock().expect("entered lock").take()
            {
                entered.send(()).expect("entered operation");
                released
                    .lock()
                    .expect("release lock")
                    .recv_timeout(Duration::from_secs(10))
                    .expect("release operation");
                observed_finished.store(true, Ordering::Release);
            }
            Ok(())
        }),
    ));
    let repo = path.to_str().expect("repo path").to_owned();
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let status =
        service.start_snapshot(repo, None, snapshot, admission, false).expect("start index");
    assert_eq!(status.indexed_count, 0);
    tokio::time::timeout(Duration::from_secs(10), started)
        .await
        .expect("blocking operation started")
        .expect("blocking operation signal");
    assert_eq!(service.scheduler.admitted_count(), 1);
    let stopping = Arc::clone(&service);
    let mut retired = tokio::task::spawn_blocking(move || {
        stopping.stop_owner_scope(HistoryOwner::in_process().key())
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let retiring = service.retiring.lock().expect("retiring registry").len();
        if retiring > 0 {
            break;
        }
        assert!(Instant::now() < deadline, "worker was not marked retiring");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!operation_finished.load(Ordering::Acquire));
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut retired).await.is_err());
    release.send(()).expect("release blocking operation");
    tokio::time::timeout(Duration::from_secs(10), retired)
        .await
        .expect("retirement finished")
        .expect("retirement task")
        .expect("retirement result");
    assert!(operation_finished.load(Ordering::Acquire));
    assert_eq!(service.scheduler.admitted_count(), 0);
    assert!(service.retiring.lock().expect("retiring registry").is_empty());
}

#[tokio::test]
async fn cached_queries_require_the_service_scope_and_current_grant_generation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    let scope = Arc::new(RepositoryScope::default());
    let foreign = Arc::new(RepositoryScope::default());
    let identity = crate::repository_scope::repository_identity_from_directory(&path).unwrap();
    for authority in [&scope, &foreign] {
        authority
            .grant_repository_identity(
                identity.clone(),
                &path,
                crate::repository_scope::GrantSource::UserDialog,
            )
            .unwrap();
    }
    let admission = HistoryAdmission::new(
        scope.clone(),
        Arc::new(scope.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let foreign_admission = HistoryAdmission::new(
        foreign.clone(),
        Arc::new(foreign.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let database = tempfile::tempdir().unwrap();
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).unwrap());
    let service = HistoryIndexService::new(
        db,
        scope.clone(),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    );
    let repo = path.to_str().unwrap().to_owned();
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || admission.checkpoint())
            .unwrap();
    let token = snapshot.identity().to_owned();
    service.start_admitted_history(repo, None, admission.clone(), false).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if service.progress(&admission, &token).unwrap().is_complete {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let other = tempfile::tempdir().unwrap();
    git(other.path(), &["init", "-b", "main"]);
    git(other.path(), &["config", "user.name", "Fixture"]);
    git(other.path(), &["config", "user.email", "fixture@example.test"]);
    git(other.path(), &["commit", "--allow-empty", "-m", "distinct foreign history"]);
    let other_repository = git2::Repository::open(other.path()).unwrap();
    let other_sha = other_repository.head().unwrap().target().unwrap().to_string();
    let other_snapshot = git_engine::capture_commit_history_snapshot(
        other.path().to_str().unwrap(),
        None,
        || Ok(()),
    )
    .unwrap();
    assert_ne!(token, other_snapshot.identity());
    let range = service.range(&admission, &token, 0, 1, None).unwrap();
    assert_eq!(range.nodes.len(), 1);
    let sha = range.nodes[0].sha.clone();
    assert_ne!(sha, other_sha);
    assert_eq!(service.position(&admission, &token, &other_sha, || Ok(())).unwrap(), None);
    assert_eq!(service.position(&admission, &token, &sha, || Ok(())).unwrap(), Some(0));
    let mut failures = Vec::new();
    failures.push(service.progress(&foreign_admission, &token).unwrap_err());
    failures.push(service.range(&foreign_admission, &token, 0, 1, None).unwrap_err());
    failures.push(service.position(&foreign_admission, &token, &sha, || Ok(())).unwrap_err());
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    scope
        .grant_repository_identity(
            identity,
            &path,
            crate::repository_scope::GrantSource::UserDialog,
        )
        .unwrap();
    let fresh = HistoryAdmission::new(
        scope.clone(),
        Arc::new(scope.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    for authority in [&admission, &fresh] {
        failures.push(service.progress(authority, &token).unwrap_err());
        failures.push(service.range(authority, &token, 0, 1, None).unwrap_err());
        failures.push(service.position(authority, &token, &sha, || Ok(())).unwrap_err());
    }
    assert_eq!(failures.len(), 9);
    for error in failures {
        assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    }
    service.shutdown().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_worker_replays_its_typed_git_error_on_every_surface() {
    const DIAGNOSTIC: &str = "env: 'python3': No such file or directory";
    const VALIDATION_PREFIX: &str = "validation rejected input";
    const GIT_EXIT_PREFIX: &str = "git operation 'history_topology' exited with status 127";
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    dispatch::grant_repository_identity(
        dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo path").to_owned();
    let deliveries = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&deliveries);
    let service = FixtureService(HistoryIndexService::new(
        Arc::new(store::open_in_memory().expect("store")),
        dispatch::scope(),
        dispatch::scheduler(),
        tokio::runtime::Handle::current(),
        Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            Err(Error::GitExit {
                operation: "history_topology",
                exit_code: 127,
                stdout: String::new(),
                stderr: DIAGNOSTIC.to_owned(),
            })
        }),
    ));
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let token = snapshot.identity().to_owned();
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    service.start(repo.clone(), None, snapshot, admission, false).expect("start");
    settled(&service).await;
    let delivered = deliveries.load(Ordering::SeqCst);
    assert!(delivered > 0, "the failing progress sink never ran");
    let mut replays = vec![
        service.progress(&repo, &token).expect_err("progress replays the worker failure"),
        service.range(&repo, &token, 0, 1).expect_err("range replays the worker failure"),
    ];
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let admission = dispatch::admit_history(repo.clone()).await.expect("admission");
    replays.push(
        service
            .start(repo.clone(), None, snapshot, admission, false)
            .expect_err("start replays the worker failure"),
    );
    let population = replays.len();
    let mut verified = 0;
    for error in &replays {
        let rendered = error.to_string();
        assert!(
            matches!(error, Error::GitExit { exit_code: 127, stderr, .. } if stderr == DIAGNOSTIC),
            "{error:?}"
        );
        assert_eq!(error.code(), "git_exit");
        assert_eq!(rendered.matches(GIT_EXIT_PREFIX).count(), 1, "{rendered}");
        assert!(!rendered.contains(VALIDATION_PREFIX), "{rendered}");
        verified += 1;
    }
    assert!(population > 0);
    assert_eq!(verified, population);
    assert_eq!(deliveries.load(Ordering::SeqCst), delivered);
    service.shutdown();
}

const ADMISSION_PROMPT_WAIT: Duration = Duration::from_millis(100);

#[tokio::test]
async fn admission_wait_wakes_on_release_even_during_unwind() {
    for panic_worker in [false, true] {
        let service = FixtureService::with_progress(
            Arc::new(store::open_in_memory().unwrap()),
            Arc::new(|_| {}),
        );
        let (attempted, refused) = std::sync::mpsc::channel();
        let finished = Arc::new(AtomicBool::new(false));
        let release = WorkerRelease {
            finished: Arc::clone(&finished),
            ready: Arc::clone(&service.admission_ready),
        };
        let (release_worker, worker_release) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _release = release;
            worker_release.recv().unwrap();
            assert!(!panic_worker, "injected worker panic");
        });
        std::thread::scope(|threads| {
            let (completed, completion) = std::sync::mpsc::channel();
            let (service, finished, attempted) = (&service, &finished, &attempted);
            let waiter = threads.spawn(move || {
                completed
                    .send(service.wait_for_admission(
                        Instant::now() + RETIREMENT_WAIT,
                        || Ok(()),
                        || {
                            if finished.load(Ordering::Acquire) {
                                Ok(())
                            } else {
                                attempted.send(()).unwrap();
                                Err(Error::HistoryIndexRetry {
                                    reason: HistoryIndexRetry::WorkersBusy,
                                })
                            }
                        },
                    ))
                    .unwrap();
            });
            refused.recv_timeout(RETIREMENT_WAIT).unwrap();
            release_worker.send(()).unwrap();
            assert!(completion.recv_timeout(ADMISSION_PROMPT_WAIT).unwrap().is_ok());
            waiter.join().unwrap();
        });
        assert_eq!(worker.join().is_err(), panic_worker);
    }
}

#[tokio::test]
async fn admission_wait_checks_cancel_without_a_worker_notification() {
    let service =
        FixtureService::with_progress(Arc::new(store::open_in_memory().unwrap()), Arc::new(|_| {}));
    let cancel = AtomicBool::new(false);
    let (attempted, refused) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        let (completed, completion) = std::sync::mpsc::channel();
        let (service, cancel, attempted) = (&service, &cancel, &attempted);
        threads.spawn(move || {
            completed
                .send(service.wait_for_admission(
                    Instant::now() + RETIREMENT_WAIT,
                    || {
                        assert!(service.admission_ready.lock.try_lock().is_ok());
                        ensure_live(&cancel)
                    },
                    || {
                        attempted.send(()).unwrap();
                        Err::<(), _>(Error::HistoryIndexRetry {
                            reason: HistoryIndexRetry::WorkersBusy,
                        })
                    },
                ))
                .unwrap();
        });
        refused.recv_timeout(RETIREMENT_WAIT).unwrap();
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            completion.recv_timeout(ADMISSION_PROMPT_WAIT).unwrap(),
            Err(Error::HistoryIndexCancelled)
        ));
    });
}

#[tokio::test]
async fn admission_release_between_refusal_and_wait_is_not_lost() {
    let service =
        FixtureService::with_progress(Arc::new(store::open_in_memory().unwrap()), Arc::new(|_| {}));
    let finished = Arc::new(AtomicBool::new(false));
    let mut release = Some(WorkerRelease {
        finished: Arc::clone(&finished),
        ready: Arc::clone(&service.admission_ready),
    });
    let mut attempts = 0;
    service
        .wait_for_admission(
            Instant::now() + ADMISSION_PROMPT_WAIT,
            || Ok(()),
            || {
                attempts += 1;
                if let Some(release) = release.take() {
                    drop(release);
                    Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy })
                } else {
                    assert!(finished.load(Ordering::Acquire));
                    Ok(())
                }
            },
        )
        .unwrap();
    assert_eq!(attempts, 2);
}

#[tokio::test]
async fn admission_notifications_do_not_extend_the_deadline() {
    let service =
        FixtureService::with_progress(Arc::new(store::open_in_memory().unwrap()), Arc::new(|_| {}));
    let mut attempts = 0;
    let started = Instant::now();
    let result = service.wait_for_admission(
        started + ADMISSION_PROMPT_WAIT,
        || Ok(()),
        || {
            attempts += 1;
            service.admission_ready.generation.fetch_add(1, Ordering::AcqRel);
            service.admission_ready.changed.notify_all();
            Err::<(), _>(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy })
        },
    );
    assert!(matches!(result, Err(Error::HistoryIndexRetry { .. })));
    assert!(attempts > 1);
    assert!(started.elapsed() < RETIREMENT_WAIT);
}

#[tokio::test]
async fn admission_reference_changes_wait_before_retrying() {
    let service =
        FixtureService::with_progress(Arc::new(store::open_in_memory().unwrap()), Arc::new(|_| {}));
    let mut attempts = 0;
    let result = service.wait_for_admission(
        Instant::now() + ADMISSION_PROMPT_WAIT,
        || Ok(()),
        || {
            attempts += 1;
            Err::<(), _>(Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged })
        },
    );
    assert!(matches!(
        result,
        Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged })
    ));
    assert!(attempts > 0);
    assert!(attempts <= 2, "references changed retried {attempts} times");
}
