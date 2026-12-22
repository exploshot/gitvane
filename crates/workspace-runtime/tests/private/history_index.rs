use super::*;
use git_fixtures::git;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};
const CAPACITY_CHILD: &str = "GITVANE_HISTORY_CAPACITY_TEST_CHILD";
const CAPACITY_TEST: &str =
    "history_index::tests::history_index_worker_leaves_capacity_for_foreground_reads";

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
async fn admission_release_between_refusal_and_wait_is_not_lost() {
    let service =
        FixtureService::with_progress(Arc::new(store::open_in_memory().unwrap()), Arc::new(|_| {}));
    let finished = Arc::new(AtomicBool::new(false));
    let mut release = Some(WorkerRelease {
        finished: Arc::clone(&finished),
        ready: Arc::clone(&service.admission_ready),
        progress: service.progress_changes.clone(),
        repo: "released".to_owned(),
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
