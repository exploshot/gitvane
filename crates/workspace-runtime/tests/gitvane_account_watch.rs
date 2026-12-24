use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shared_errors::{Error, RelayRefusal, RelaySpaceError, RelayWatchError, Result};
use shared_types::QuotaClaim;
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollmentPoll, RelayWatchEvent,
    RepositoryHint,
};
use shared_types::provider::ProviderKind;
use store::SpaceHash;
use team_docs::{SpaceId, Zeroizing};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::{Instant, timeout};
use workspace_runtime::gitvane_account::{
    AccountEvent, AccountRelay, AccountWatch, AttemptCredential, EnrolledAttempt,
    GitVaneAccountService, RelayFuture, WATCH_RETRY_BASE, WATCH_RETRY_CAP, WATCH_SLOW_RETRY,
    WatchHint, WatchHints,
};
use workspace_runtime::live_spaces::{LiveSpaces, SPACE_COLLECT_DELAY, SpaceEvent, SpaceNotice};
use workspace_runtime::pull_request_sync_coordinator::{
    PullRequestSyncCoordinator, SaasState, SyncEvent,
};
use workspace_runtime::space_admin::{AccessCut, SpaceAccount};
use workspace_runtime::space_log::{Replacement, SpaceLog};
use workspace_runtime::space_sync::PublishOutcome;

use crate::memory_key_vault::memory_vault;
use crate::space_sync::{MemoryLog, OWNER, READER, REMOVED, Team, space};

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
    fn watch(&self, _: broadcast::Sender<WatchHint>) -> RelayFuture<'_, Box<dyn AccountWatch>> {
        Box::pin(async move {
            let (send, receive) = oneshot::channel();
            self.attempts.send((Instant::now(), send)).unwrap();
            receive.await.unwrap()
        })
    }
}

struct Session {
    events: mpsc::UnboundedReceiver<Result<Option<AccountEvent>>>,
    account: NoAccount,
    log: Box<dyn SpaceLog>,
    dropped: Option<oneshot::Sender<()>>,
}

impl AccountWatch for Session {
    fn hand_presence_to(&mut self, _: mpsc::Sender<team_docs::RelayedPresence>) -> bool {
        false
    }

    fn send_presence<'a>(&'a mut self, _: SpaceId, _: Option<&'a [u8]>) -> RelayFuture<'a, ()> {
        unreachable!()
    }

    fn next_event(&mut self) -> RelayFuture<'_, Option<AccountEvent>> {
        Box::pin(async move { self.events.recv().await.unwrap() })
    }

    fn spaces(&mut self) -> (&mut dyn SpaceAccount, &mut dyn SpaceLog) {
        (&mut self.account, self.log.as_mut())
    }
}

struct NoAccount;

impl SpaceAccount for NoAccount {
    fn origin(&self) -> &str {
        unreachable!()
    }

    fn create_space(&mut self) -> RelayFuture<'_, SpaceId> {
        unreachable!()
    }

    fn create_invite(&mut self, _: SpaceId) -> RelayFuture<'_, Zeroizing<String>> {
        unreachable!()
    }

    fn accept_invite<'a>(&'a mut self, _: &'a str) -> RelayFuture<'a, SpaceId> {
        unreachable!()
    }

    fn cut_access<'a>(&'a mut self, _: SpaceId, _: &'a AccessCut) -> RelayFuture<'a, ()> {
        unreachable!()
    }
}

struct FailingLog(Arc<AtomicUsize>, Error);

impl SpaceLog for FailingLog {
    fn checks_relied_entries(&self) -> bool {
        unreachable!()
    }

    fn owns(&mut self, _: SpaceId) -> RelayFuture<'_, bool> {
        unreachable!()
    }

    fn entries_after(&mut self, _: SpaceId, _: u64) -> RelayFuture<'_, Vec<(u64, SpaceHash)>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let error = self.1.clone();
        Box::pin(async move { Err(error) })
    }

    fn get(&mut self, _: SpaceId, _: SpaceHash) -> RelayFuture<'_, Vec<u8>> {
        unreachable!()
    }

    fn put<'a>(&'a mut self, _: SpaceId, _: &'a [u8], _: QuotaClaim) -> RelayFuture<'a, SpaceHash> {
        unreachable!()
    }

    fn append(&mut self, _: SpaceId, _: SpaceHash, _: QuotaClaim) -> RelayFuture<'_, u64> {
        unreachable!()
    }

    fn replace<'a>(
        &'a mut self,
        _: SpaceId,
        _: &'a Replacement,
        _: QuotaClaim,
    ) -> RelayFuture<'a, u64> {
        unreachable!()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.dropped.take().unwrap().send(()).ok();
    }
}

type Accepted = (mpsc::UnboundedSender<Result<Option<AccountEvent>>>, oneshot::Receiver<()>);

fn accept(request: Request) -> Accepted {
    accept_with(request, MemoryLog::default())
}

fn accept_with(request: Request, log: impl SpaceLog + 'static) -> Accepted {
    let (events, receiver) = mpsc::unbounded_channel();
    let (dropped, closed) = oneshot::channel();
    let session = Session {
        events: receiver,
        account: NoAccount,
        log: Box::new(log),
        dropped: Some(dropped),
    };
    assert!(request.1.send(Ok(Box::new(session))).is_ok());
    (events, closed)
}

struct Fixture {
    _directory: tempfile::TempDir,
    _spaces: Option<tempfile::TempDir>,
    coordinator: Arc<PullRequestSyncCoordinator>,
    spaces: Arc<LiveSpaces>,
    relay: Arc<Relay>,
    attempts: mpsc::UnboundedReceiver<Request>,
    service: GitVaneAccountService,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
        let mut fixture = Self::with_spaces(LiveSpaces::new(store, memory_vault()));
        fixture._spaces = Some(directory);
        fixture
    }

    fn with_spaces(spaces: LiveSpaces) -> Self {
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
        Self {
            _directory: directory,
            _spaces: None,
            coordinator,
            spaces: Arc::new(spaces),
            relay,
            attempts: receiver,
            service,
        }
    }
    async fn start(&self) -> Result<WatchHints> {
        self.service.start_watch(self.coordinator.clone(), self.spaces.clone()).await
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
    let (first, second) = tokio::join!(fixture.start(), fixture.start());
    let mut first = first.unwrap();
    let mut second = second.unwrap();
    assert_eq!(next(&mut first).await, WatchHint::RefreshEverything);
    assert_eq!(next(&mut second).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Watching)))).unwrap();
    assert_eq!(next(&mut first).await, WatchHint::RefreshEverything);
    assert_eq!(next(&mut second).await, WatchHint::RefreshEverything);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Hint(hint()))))).unwrap();
    assert_eq!(next(&mut first).await, WatchHint::Repository(hint()));
    assert_eq!(fixture.saas(), SaasState::Ok);
    assert!(fixture.attempts.try_recv().is_err());
    let other = Fixture::new();
    assert!(matches!(other.start().await, Err(Error::GitVaneAccountBusy)));
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn a_spaces_event_is_forwarded_as_its_own_hint() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    let mut hints = fixture.start().await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Watching)))).unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Spaces)))).unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::Spaces);
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn normal_ends_reconnect_with_growing_capped_jitter_and_refresh_every_time() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    let mut hints = fixture.start().await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let mut request = fixture.attempt().await;
    let mut previous_delay = Duration::ZERO;
    for index in 0..10 {
        let connected_at = request.0;
        let (events, closed) = accept(request);
        events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Watching)))).unwrap();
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
    let mut hints = fixture.start().await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Watching)))).unwrap();
    next(&mut hints).await;
    fixture.service.disconnect().await.unwrap();
    timeout(WATCH_RETRY_BASE, closed).await.unwrap().unwrap();
    assert_eq!(fixture.saas(), SaasState::SignedOut);
    fixture.service.begin().await.unwrap();
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Watching)))).unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn unauthorized_is_revoked_and_waits_for_a_new_account() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    let mut hints = fixture.start().await.unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Err(Error::RelayWatch { reason: RelayWatchError::Unauthorized })).unwrap();
    wait_closed(closed).await;
    assert_eq!(fixture.saas(), SaasState::Refused);
    *fixture.relay.status.lock().unwrap() = status(GitVaneConnectionState::Revoked, "device");
    assert_eq!(fixture.service.status().await.unwrap().state, GitVaneConnectionState::Revoked);
    tokio::time::advance(WATCH_SLOW_RETRY * 2).await;
    tokio::task::yield_now().await;
    assert!(fixture.attempts.try_recv().is_err());
    *fixture.relay.status.lock().unwrap() =
        status(GitVaneConnectionState::Connected, "replacement");
    fixture.service.status().await.unwrap();
    let (events, closed) = accept(fixture.attempt().await);
    events.send(Ok(Some(AccountEvent::Watch(RelayWatchEvent::Watching)))).unwrap();
    assert_eq!(next(&mut hints).await, WatchHint::RefreshEverything);
    stop(&fixture.service).await;
    wait_closed(closed).await;
}

#[tokio::test(start_paused = true)]
async fn disconnect_prevents_an_older_status_from_republishing_connected() {
    let _serial = SERIAL.lock().await;
    let mut fixture = Fixture::new();
    fixture.start().await.unwrap();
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
    assert_eq!(fixture.saas(), SaasState::SignedOut);
    assert!(fixture.attempts.try_recv().is_err());
    stop(&fixture.service).await;
}

fn live_spaces(store: &Arc<store::SqlStore>, seed: u8) -> LiveSpaces {
    let vault = memory_vault();
    vault.write(&[seed; 32]).unwrap();
    LiveSpaces::new(Arc::clone(store), vault)
}

async fn synced(notices: &mut broadcast::Receiver<SpaceNotice>) -> PublishOutcome {
    let notice = timeout(DEADLINE, notices.recv()).await.unwrap().unwrap();
    assert_eq!(notice.space, space());
    match notice.event {
        SpaceEvent::Synced(report) => report.outcome,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_local_save_is_published_and_a_log_event_is_pulled_while_the_watch_runs() {
    let _serial = SERIAL.lock().await;
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let mut fixture = Fixture::with_spaces(live_spaces(&owner.store, OWNER));
    let mut notices = fixture.spaces.subscribe();
    let _hints = fixture.start().await.unwrap();
    let (events, _closed) = accept_with(fixture.attempt().await, team.log.clone());
    assert_eq!(synced(&mut notices).await.published, 0);

    owner.write("saved");
    while synced(&mut notices).await.published == 0 {}
    reader.pull().await;
    assert_eq!(reader.threads(), ["saved"]);

    reader.write("reply");
    assert_eq!(reader.publish().await, 1);
    events.send(Ok(Some(AccountEvent::SpaceLog(space())))).unwrap();
    while synced(&mut notices).await.pulled.merged == 0 {}
    assert_eq!(owner.threads(), reader.threads());
    stop(&fixture.service).await;
}

#[tokio::test]
async fn a_full_space_gets_room_from_its_owner_and_another_admin_is_told_once_and_keeps_reading() {
    let _serial = SERIAL.lock().await;
    for foreign in [false, true] {
        let team = Team::new();
        let (admin, reader) = (team.device(OWNER), team.device(READER));
        for thread in ["one", "two"] {
            reader.write(thread);
            assert_eq!(reader.publish().await, 1);
        }
        admin.write("three");
        team.log.with(|relay| {
            relay.full = true;
            relay.foreign = foreign;
        });
        let mut fixture = Fixture::with_spaces(live_spaces(&admin.store, OWNER));
        let mut notices = fixture.spaces.subscribe();
        let _hints = fixture.start().await.unwrap();
        let (events, _closed) = accept_with(fixture.attempt().await, team.log.clone());
        if foreign {
            let notice = timeout(DEADLINE, notices.recv()).await.unwrap().unwrap();
            let told = RelaySpaceError::OwnerMakesRoom;
            assert!(matches!(
                notice.event,
                SpaceEvent::Failed(Error::RelaySpace { reason }) if reason == told
            ));
            team.log.with(|relay| relay.full = false);
            reader.write("four");
            assert_eq!(reader.publish().await, 1);
            team.log.with(|relay| relay.full = true);
            events.send(Ok(Some(AccountEvent::SpaceLog(space())))).unwrap();
            while admin.threads().len() < 4 {
                synced(&mut notices).await;
            }
            assert_eq!(team.log.hashes().len(), 5);
        } else {
            assert_eq!(synced(&mut notices).await.replaced, 2);
            reader.pull().await;
            assert_eq!(reader.threads().len(), 3);
            assert_eq!(team.log.hashes().len(), 3);
        }
        stop(&fixture.service).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_removed_device_reports_the_stop_once_and_does_not_ask_the_relay_again() {
    let _serial = SERIAL.lock().await;
    let team = Team::new();
    let removed = team.device(REMOVED);
    let mut fixture = Fixture::with_spaces(live_spaces(&removed.store, REMOVED));
    let mut notices = fixture.spaces.subscribe();
    let _hints = fixture.start().await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let forbidden = Error::RelaySpace { reason: RelaySpaceError::Relay(RelayRefusal::Forbidden) };
    for round in 0..3 {
        let log = FailingLog(Arc::clone(&calls), forbidden.clone());
        let (events, closed) = accept_with(fixture.attempt().await, log);
        if round == 0 {
            let notice = timeout(DEADLINE, notices.recv()).await.unwrap().unwrap();
            let forbidden = RelaySpaceError::Relay(RelayRefusal::Forbidden);
            assert!(matches!(
                notice.event,
                SpaceEvent::Stopped(Error::RelaySpace { reason }) if reason == forbidden
            ));
        }
        tokio::time::sleep(SPACE_COLLECT_DELAY * 2).await;
        events.send(Ok(None)).unwrap();
        wait_closed(closed).await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(notices.try_recv().is_err());
    stop(&fixture.service).await;
}

#[tokio::test(start_paused = true)]
async fn a_space_that_ends_the_connection_waits_before_it_is_tried_again() {
    let _serial = SERIAL.lock().await;
    let team = Team::new();
    let owner = team.device(OWNER);
    let mut fixture = Fixture::with_spaces(live_spaces(&owner.store, OWNER));
    let _hints = fixture.start().await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let failing = || {
        let lost = Error::RelayWatch { reason: RelayWatchError::Transport };
        FailingLog(Arc::clone(&calls), lost)
    };
    let (_first, closed) = accept_with(fixture.attempt().await, failing());
    timeout(DEADLINE, closed).await.unwrap().unwrap();
    let (_second, closed) = accept_with(fixture.attempt().await, failing());
    tokio::time::sleep(SPACE_COLLECT_DELAY * 2).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    timeout(DEADLINE, closed).await.unwrap().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    stop(&fixture.service).await;
}
