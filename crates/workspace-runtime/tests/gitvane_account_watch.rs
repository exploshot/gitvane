use std::sync::{Arc, Mutex};
use std::time::Duration;

use shared_errors::{Error, RelayWatchError, Result};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollmentPoll, RelayWatchEvent,
    RepositoryHint,
};
use shared_types::provider::ProviderKind;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};
use workspace_runtime::gitvane_account::{
    AccountRelay, AccountWatch, AttemptCredential, EnrolledAttempt, GitVaneAccountService,
    RelayFuture, WATCH_RETRY_BASE, WATCH_RETRY_CAP, WATCH_SLOW_RETRY, WatchHint, WatchHints,
};
use workspace_runtime::pull_request_sync_coordinator::{
    PullRequestSyncCoordinator, SaasState, SyncEvent,
};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const DEADLINE: Duration = Duration::from_secs(1000);
type Request = (Instant, oneshot::Sender<Result<Box<dyn AccountWatch>>>);

struct Relay {
    status: Mutex<GitVaneAccountStatus>,
    attempts: mpsc::UnboundedSender<Request>,
    status_gate: Mutex<Option<oneshot::Receiver<()>>>,
    status_started: tokio::sync::Notify,
    offline: std::sync::atomic::AtomicBool,
}

fn status(state: GitVaneConnectionState, device: &str) -> GitVaneAccountStatus {
    GitVaneAccountStatus {
        state,
        device_id: Some(device.to_owned()),
        enrollment: None,
        endpoint: None,
    }
}

impl AccountRelay for Relay {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt> {
        Box::pin(async {
            Ok(EnrolledAttempt {
                credential: AttemptCredential::new("secret-not-for-debug".to_owned()),
                user_code: "code".to_owned(),
                verification_url: "https://relay.example/link".to_owned(),
                expires_in_seconds: 600,
                poll_interval_seconds: 1,
            })
        })
    }
    fn poll<'a>(&'a self, _: &'a AttemptCredential) -> RelayFuture<'a, GitVaneEnrollmentPoll> {
        Box::pin(async move {
            *self.status.lock().unwrap() = status(GitVaneConnectionState::Connected, "new-device");
            Ok(GitVaneEnrollmentPoll::Approved { device_id: "new-device".to_owned() })
        })
    }
    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus> {
        Box::pin(async move {
            let captured = self.status.lock().unwrap().clone();
            let gate = self.status_gate.lock().unwrap().take();
            self.status_started.notify_one();
            if let Some(gate) = gate {
                gate.await.unwrap();
            }
            if self.offline.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::RelayWatch { reason: RelayWatchError::Transport });
            }
            Ok(captured)
        })
    }
    fn local_status(&self) -> Result<GitVaneAccountStatus> {
        Ok(self.status.lock().unwrap().clone())
    }
    fn watch_jitter(&self) -> u64 {
        124
    }
    fn disconnect(&self) -> RelayFuture<'_, ()> {
        Box::pin(async move {
            *self.status.lock().unwrap() = status(GitVaneConnectionState::Disconnected, "device");
            Ok(())
        })
    }
    fn watch(&self) -> RelayFuture<'_, Box<dyn AccountWatch>> {
        Box::pin(async move {
            let (send, receive) = oneshot::channel();
            self.attempts.send((Instant::now(), send)).unwrap();
            receive.await.unwrap()
        })
    }
}

struct Session {
    events: mpsc::UnboundedReceiver<Result<Option<RelayWatchEvent>>>,
    dropped: Option<oneshot::Sender<()>>,
}

impl AccountWatch for Session {
    fn next_event(&mut self) -> RelayFuture<'_, Option<RelayWatchEvent>> {
        Box::pin(async move { self.events.recv().await.unwrap() })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.dropped.take().unwrap().send(()).ok();
    }
}

fn accept(
    request: Request,
) -> (mpsc::UnboundedSender<Result<Option<RelayWatchEvent>>>, oneshot::Receiver<()>) {
    let (events, receiver) = mpsc::unbounded_channel();
    let (dropped, closed) = oneshot::channel();
    assert!(
        request.1.send(Ok(Box::new(Session { events: receiver, dropped: Some(dropped) }))).is_ok()
    );
    (events, closed)
}

struct Fixture {
    _directory: tempfile::TempDir,
    coordinator: Arc<PullRequestSyncCoordinator>,
    relay: Arc<Relay>,
    attempts: mpsc::UnboundedReceiver<Request>,
    service: GitVaneAccountService,
}

impl Fixture {
    fn new() -> Self {
        let (directory, coordinator) = super::pull_request_sync_coordinator::watch_coordinator();
        let (attempts, receiver) = mpsc::unbounded_channel();
        let relay = Arc::new(Relay {
            status: Mutex::new(status(GitVaneConnectionState::Connected, "device")),
            attempts,
            status_gate: Mutex::new(None),
            status_started: tokio::sync::Notify::new(),
            offline: std::sync::atomic::AtomicBool::new(false),
        });
        let service = GitVaneAccountService::new(relay.clone());
        Self { _directory: directory, coordinator, relay, attempts: receiver, service }
    }
    async fn attempt(&mut self) -> Request {
        timeout(DEADLINE, self.attempts.recv()).await.unwrap().unwrap()
    }
    fn saas(&self) -> SaasState {
        match self.coordinator.current_states().unwrap()[1] {
            SyncEvent::SaasState(state) => state,
            _ => panic!("missing SaaS state"),
        }
    }
}

async fn next(hints: &mut WatchHints) -> WatchHint {
    timeout(DEADLINE, hints.recv()).await.unwrap().unwrap()
}

async fn stop(service: &GitVaneAccountService) {
    timeout(WATCH_RETRY_BASE, service.stop_watch()).await.unwrap().unwrap();
}

async fn wait_closed(receiver: oneshot::Receiver<()>) {
    timeout(WATCH_RETRY_BASE, receiver).await.unwrap().unwrap();
}

fn hint() -> RepositoryHint {
    RepositoryHint { kind: ProviderKind::GitHub, remote_id: "123".to_owned() }
}

#[tokio::test(start_paused = true)]
async fn connects_delivers_hints_and_two_callers_share_one_process_session() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    fixture.coordinator.report_saas(SaasState::Down).unwrap();
    let (first, second) = tokio::join!(
        fixture.service.start_watch(fixture.coordinator.clone()),
        fixture.service.start_watch(fixture.coordinator.clone())
    );
    let mut first = first.unwrap();
    let mut second = second.unwrap();
    assert_eq!(next(&mut first).await, WatchHint::RefreshEverything);
    assert_eq!(next(&mut second).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(RelayWatchEvent::Watching))).unwrap();
    assert_eq!(next(&mut first).await, WatchHint::RefreshEverything);
    assert_eq!(next(&mut second).await, WatchHint::RefreshEverything);
    events.send(Ok(Some(RelayWatchEvent::Hint(hint())))).unwrap();
    assert_eq!(next(&mut first).await, WatchHint::Repository(hint()));
    assert_eq!(fixture.saas(), SaasState::Ok);
    assert!(fixture.attempts.try_recv().is_err());
    let other = Fixture::new();
    assert!(matches!(
        other.service.start_watch(other.coordinator.clone()).await,
        Err(Error::GitVaneAccountBusy)
    ));
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn normal_ends_reconnect_with_growing_capped_jitter_and_refresh_every_time() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    let mut hints = fixture.service.start_watch(fixture.coordinator.clone()).await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let mut request = fixture.attempt().await;
    let mut previous_delay = Duration::ZERO;
    for index in 0..10 {
        let connected_at = request.0;
        let (events, closed) = accept(request);
        events.send(Ok(Some(RelayWatchEvent::Watching))).unwrap();
        assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
        events.send(Ok(None)).unwrap();
        wait_closed(closed).await;
        request = fixture.attempt().await;
        let delay = request.0 - connected_at;
        let ceiling = (WATCH_RETRY_BASE * (1 << index)).min(WATCH_RETRY_CAP);
        assert!(delay >= ceiling * 3 / 4 && delay < ceiling, "{delay:?}, {ceiling:?}");
        assert_eq!(delay, ceiling - Duration::from_millis(125));
        if ceiling < WATCH_RETRY_CAP {
            assert!(delay > previous_delay);
        }
        previous_delay = delay;
    }
    assert_eq!(fixture.saas(), SaasState::Ok);
    stop(&fixture.service).await;
}

#[tokio::test(start_paused = true)]
async fn sign_out_interrupts_connected_session_and_new_enrollment_restarts_it() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    let mut hints = fixture.service.start_watch(fixture.coordinator.clone()).await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(RelayWatchEvent::Watching))).unwrap();
    next(&mut hints).await;
    fixture.service.disconnect().await.unwrap();
    timeout(WATCH_RETRY_BASE, closed).await.unwrap().unwrap();
    assert_eq!(fixture.saas(), SaasState::Disabled);
    fixture.service.begin().await.unwrap();
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(RelayWatchEvent::Watching))).unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn unauthorized_is_revoked_and_waits_for_a_new_account() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    let mut hints = fixture.service.start_watch(fixture.coordinator.clone()).await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Err(Error::RelayWatch { reason: RelayWatchError::Unauthorized })).unwrap();
    wait_closed(closed).await;
    *fixture.relay.status.lock().unwrap() = status(GitVaneConnectionState::Revoked, "device");
    assert_eq!(fixture.service.status().await.unwrap().state, GitVaneConnectionState::Revoked);
    tokio::time::advance(WATCH_SLOW_RETRY * 2).await;
    tokio::task::yield_now().await;
    assert!(fixture.attempts.try_recv().is_err());
    *fixture.relay.status.lock().unwrap() =
        status(GitVaneConnectionState::Connected, "replacement");
    fixture.service.status().await.unwrap();
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(RelayWatchEvent::Watching))).unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn disconnect_prevents_an_older_status_from_republishing_connected() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    fixture.service.start_watch(fixture.coordinator.clone()).await.unwrap();
    let (_events, closed) = accept(fixture.attempt().await);
    let (release, gate) = oneshot::channel();
    *fixture.relay.status_gate.lock().unwrap() = Some(gate);
    let checking = fixture.service.status();
    tokio::pin!(checking);
    tokio::select! {
        _ = &mut checking => panic!("status should wait"),
        () = fixture.relay.status_started.notified() => {}
    }
    fixture.service.disconnect().await.unwrap();
    wait_closed(closed).await;
    release.send(()).unwrap();
    assert_eq!(checking.await.unwrap().state, GitVaneConnectionState::Disconnected);
    assert_eq!(fixture.saas(), SaasState::Disabled);
    assert!(fixture.attempts.try_recv().is_err());
    stop(&fixture.service).await;
}
