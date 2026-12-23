use super::*;
use git_fixtures::git;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
const CAPACITY_CHILD: &str = "GITVANE_HISTORY_CAPACITY_TEST_CHILD";
const CAPACITY_TEST: &str =
    "history_index::tests::history_index_worker_leaves_capacity_for_foreground_reads";

#[tokio::test]
async fn history_index_worker_leaves_capacity_for_foreground_reads() {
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
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            crate::repository_scope::repository_identity_from_directory(&path).unwrap(),
            &path,
            crate::repository_scope::GrantSource::UserDialog,
        )
        .unwrap();
    let admission = HistoryAdmission::new(
        scope.clone(),
        Arc::new(scope.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let history_scheduler = scheduler.clone();
    let (history_entered, history_started) = tokio::sync::oneshot::channel();
    let (release_history, wait_history) = std::sync::mpsc::channel();
    let history = tokio::spawn(async move {
        run_history_operation(
            &history_scheduler,
            GitOperationKind::BackgroundRead,
            admission,
            &AtomicBool::new(false),
            move |_, _| {
                let _ = history_entered.send(());
                wait_history.recv().map_err(|error| invalid(error.to_string()))
            },
        )
        .await
    });
    let (read_entered, read_started) = tokio::sync::oneshot::channel();
    let (release_read, wait_read) = std::sync::mpsc::channel();
    let read_scheduler = scheduler.clone();
    let read = tokio::spawn(async move {
        read_scheduler
            .run(
                GitOperationKind::Read,
                None,
                Some(crate::jobs::named_job("held-read").unwrap()),
                move |_| {
                    let _ = read_entered.send(());
                    wait_read.recv().map_err(|error| invalid(error.to_string()))
                },
            )
            .await
    });
    history_started.await.unwrap();
    read_started.await.unwrap();
    let foreground = scheduler
        .run(
            GitOperationKind::Read,
            None,
            Some(crate::jobs::named_job("foreground-read").unwrap()),
            |_| Ok(42_u32),
        )
        .await;
    let heavy = scheduler
        .run(
            GitOperationKind::HeavyRead,
            None,
            Some(crate::jobs::named_job("foreground-heavy-read").unwrap()),
            |_| Ok(43_u32),
        )
        .await;
    release_history.send(()).unwrap();
    release_read.send(()).unwrap();
    history.await.unwrap().unwrap();
    read.await.unwrap().unwrap();
    assert_eq!(foreground.unwrap(), 42);
    assert_eq!(heavy.unwrap(), 43);
}

async fn settled(service: &HistoryIndexService) {
    let workers = {
        let mut entries = service.entries.lock().unwrap();
        assert!(!entries.is_empty());
        entries.values_mut().filter_map(|entry| entry.worker.take()).collect::<Vec<_>>()
    };
    assert!(!workers.is_empty());
    tokio::task::spawn_blocking(move || {
        for worker in workers {
            worker.join().unwrap();
        }
    })
    .await
    .unwrap();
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
        Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            if let Some(entered) = entered.lock().unwrap().take() {
                entered.send(()).unwrap();
                wait.lock().unwrap().recv().unwrap();
            }
            Ok(())
        }),
    ));
    let repo = path.to_str().unwrap().to_owned();
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || admitted.checkpoint()).unwrap();
    let token = snapshot.identity().to_owned();
    service.start_admitted_history(repo, None, admitted.clone(), false).unwrap();
    started.await.unwrap();
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let (key, cancel) = {
        let entries = service.entries.lock().unwrap();
        assert_eq!(entries.len(), 1);
        let entry = entries.values().next().unwrap();
        (entry.store_key.clone(), entry.cancel.clone())
    };
    assert_eq!(store::get_commit_index_status(&db, &key).unwrap().unwrap().indexed_count, 0);
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    let weak = Arc::downgrade(&service);
    let finishing = service.clone();
    let joined = tokio::task::spawn_blocking(move || finishing.shutdown());
    drop(service);
    assert!(weak.upgrade().is_some());
    while !cancel.load(Ordering::SeqCst) {
        tokio::task::yield_now().await;
    }
    release.send(()).unwrap();
    joined.await.unwrap().unwrap();
    assert!(weak.upgrade().is_none());
    let status = store::get_commit_index_status(&db, &key).unwrap().unwrap();
    assert_eq!(status.snapshot, token);
    assert_eq!(status.indexed_count, 0);
    assert!(!status.is_complete);
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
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
    settled(&service).await;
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
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Fixture"]);
    git(&path, &["config", "user.email", "fixture@example.test"]);
    git(&path, &["commit", "--allow-empty", "-m", "one"]);
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            crate::repository_scope::repository_identity_from_directory(&path).unwrap(),
            &path,
            crate::repository_scope::GrantSource::UserDialog,
        )
        .unwrap();
    let admission = HistoryAdmission::new(
        scope.clone(),
        Arc::new(scope.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let repo = path.to_str().expect("repo path").to_owned();
    let deliveries = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&deliveries);
    let service = HistoryIndexService::new(
        Arc::new(store::open_in_memory().expect("store")),
        scope,
        GitScheduler::new(Default::default()).unwrap(),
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
    );
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let token = snapshot.identity().to_owned();
    service.start_snapshot(repo.clone(), None, snapshot, admission.clone(), false).expect("start");
    settled(&service).await;
    let delivered = deliveries.load(Ordering::SeqCst);
    assert!(delivered > 0, "the failing progress sink never ran");
    let mut replays = vec![
        service.progress(&admission, &token).expect_err("progress replays the worker failure"),
        service
            .range(&admission, &token, 0, 1, None)
            .expect_err("range replays the worker failure"),
    ];
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    replays.push(
        service
            .start_snapshot(repo.clone(), None, snapshot, admission, false)
            .expect_err("start replays the worker failure"),
    );
    let population = replays.len();
    let mut verified = 0;
    for error in &replays {
        assert!(
            matches!(error, Error::GitExit { exit_code: 127, stderr, .. } if stderr == DIAGNOSTIC),
            "{error:?}"
        );
        assert_eq!(error.code(), "git_exit");
        verified += 1;
    }
    assert!(population > 0);
    assert_eq!(verified, population);
    assert_eq!(deliveries.load(Ordering::SeqCst), delivered);
    service.shutdown().unwrap();
}
