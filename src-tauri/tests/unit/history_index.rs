use super::*;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

#[tokio::test]
async fn history_index_worker_leaves_capacity_for_foreground_reads() {
    use crate::ipc::dispatch::{self, GitOperationKind};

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

async fn settled(service: &HistoryIndexService) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let finished = service
            .entries
            .lock()
            .expect("entries")
            .values()
            .all(|entry| entry.worker.as_ref().is_none_or(JoinHandle::is_finished));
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
    crate::ipc::dispatch::grant_repository_identity(
        crate::ipc::dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        crate::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo text").to_owned();
    let database = tempfile::tempdir().expect("store directory");
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).expect("store"));
    let deliveries = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&deliveries);
    let service = HistoryIndexService::with_progress(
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
    let admission = crate::ipc::dispatch::admit_history(repo.clone()).await.expect("admission");
    service.start(repo.clone(), None, snapshot, admission, false).expect("start");
    settled(&service).await;
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let failure = service.progress(&repo, &token).expect_err("poll latched failure");
    assert!(failure.to_string().contains("Git command worker did not complete"));
    for _ in 0..3 {
        let snapshot =
            git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
        let admission = crate::ipc::dispatch::admit_history(repo.clone()).await.expect("admission");
        let error = service
            .start(repo.clone(), None, snapshot, admission, false)
            .expect_err("latched failure");
        assert!(error.to_string().contains("Git command worker did not complete"));
    }
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("retry snapshot");
    let admission =
        crate::ipc::dispatch::admit_history(repo.clone()).await.expect("retry admission");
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
    let key = service.entries.lock().expect("entries").keys().next().expect("index key").clone();
    service.shutdown();

    let prefix_directory = tempfile::tempdir().expect("prefix store directory");
    let prefix_db = Arc::new(
        store::open_or_create(&prefix_directory.path().join("state.redb")).expect("prefix store"),
    );
    store::begin_commit_index(&prefix_db, &key, &token).expect("prefix begin");
    let prefix = store::append_indexed_commits(&prefix_db, &key, &token, 0, &expected[..1])
        .expect("persist one of three");
    assert_eq!(prefix.indexed_count, 1);
    let prefix_service = HistoryIndexService::with_progress(prefix_db, Arc::new(|_| {}));
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("prefix snapshot");
    let admission =
        crate::ipc::dispatch::admit_history(repo.clone()).await.expect("prefix admission");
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
    store::append_indexed_commits(&pending_db, &key, "old-snapshot", 0, &expected)
        .expect("old rows");
    store::finish_commit_index(&pending_db, &key, "old-snapshot").expect("old finish");
    let pending_service =
        Arc::new(HistoryIndexService::with_progress(Arc::clone(&pending_db), Arc::new(|_| {})));
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("pending snapshot");
    let admission =
        crate::ipc::dispatch::admit_history(repo.clone()).await.expect("pending admission");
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
    assert!(!pending_service
        .entries
        .lock()
        .expect("entries")
        .get(&key)
        .expect("pending entry")
        .cancel
        .load(Ordering::Acquire));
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
    assert!(pending_service
        .progress(other_repo.path().to_str().expect("other repo text"), &token)
        .is_err());
    store::begin_commit_index(&pending_db, &key, "replacement").expect("replace metadata");
    let mismatch = pending_service.progress(&repo, &token).expect_err("mismatched metadata");
    assert!(mismatch.to_string().contains("metadata missing"));
    pending_service.shutdown();
    assert!(pending_service
        .progress(&repo, &token)
        .expect_err("stopped polling")
        .to_string()
        .contains(INDEX_STOPPED));
}

#[test]
fn snapshot_progress_reports_cached_total_cancellation_and_missing_metadata() {
    let root = tempfile::tempdir().expect("repo directory");
    let canonical_repo = root.path().canonicalize().expect("canonical repo");
    let repo = canonical_repo.to_str().expect("repo text").to_owned();
    let database = tempfile::tempdir().expect("store directory");
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).expect("store"));
    let service = HistoryIndexService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
    let token = "cached-snapshot";
    let key = "cached-key";
    let cancel = Arc::new(AtomicBool::new(false));
    service.entries.lock().expect("entries").insert(
        key.to_owned(),
        Entry {
            canonical_repo,
            repo: repo.clone(),
            snapshot: token.to_owned(),
            cancel: Arc::clone(&cancel),
            worker: None,
            total: Arc::new(AtomicU64::new(7)),
            failure: Arc::new(Mutex::new(None)),
        },
    );
    assert!(service
        .progress(&repo, token)
        .expect_err("missing metadata")
        .to_string()
        .contains("metadata missing"));
    store::begin_commit_index(&db, key, token).expect("begin metadata");
    let progress = service.progress(&repo, token).expect("cached status");
    assert_eq!(progress.snapshot, token);
    assert_eq!(progress.total_count, Some(7));
    assert_eq!(progress.indexed_count, 0);
    assert!(!progress.is_complete);
    cancel.store(true, Ordering::Release);
    assert!(service
        .progress(&repo, token)
        .expect_err("cancelled snapshot")
        .to_string()
        .contains(INDEX_STOPPED));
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
    crate::ipc::dispatch::grant_repository_identity(
        crate::ipc::dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        crate::ipc::dispatch::GrantSource::UserDialog,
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
        let service = HistoryIndexService::with_progress(Arc::clone(&db), Arc::new(|_| {}));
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
            let admission =
                crate::ipc::dispatch::admit_history(repo.clone()).await.expect("history admission");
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
                .iter()
                .map(|(key, entry)| {
                    let status = store::get_commit_index_status(&db, key)
                        .expect("namespace status")
                        .expect("namespace metadata");
                    assert_eq!(status.snapshot, entry.snapshot);
                    assert!(status.is_complete);
                    (key.clone(), (entry.snapshot.clone(), status.indexed_count))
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
