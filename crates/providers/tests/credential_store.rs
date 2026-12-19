use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use providers::contract::auth::ApiToken;
use providers::credential_store::{
    CREDENTIAL_STORE_DEADLINE, Keychain, delete_with, mutation_revision, read_fresh_with,
    read_with, read_with_deadline, retry_all, write_guarded_with_deadline, write_with,
};
use providers::issue_tracker::ValidatedTrackerConnection;
use providers::jira::{JiraCredential, OsJiraCredentialStore};
use shared_errors::{CredentialStoreUnavailableReason, Error};

const SERVICE: &str = "credential-store-test";
const RETRY_ACCOUNT: &str = "retry-account";
const LATE_ACCOUNT: &str = "late-account";
const STALE_ACCOUNT: &str = "stale-account";
const WAIT_MARGIN: Duration = Duration::from_millis(500);
const TEST_DEADLINE: Duration = Duration::from_millis(50);
const STALE_SETTLE: Duration = Duration::from_millis(200);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
static RETRY_TESTS: Mutex<()> = Mutex::new(());

fn read_timed(
    account: &str,
    call: impl FnOnce() -> std::result::Result<Option<Vec<u8>>, keyring::Error> + Send + 'static,
) -> shared_errors::Result<Option<Vec<u8>>> {
    read_with_deadline(SERVICE, account, TEST_DEADLINE, call)
}

fn slow(result: shared_errors::Result<Option<Vec<u8>>>) {
    assert!(matches!(
        result,
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
}

fn wait_for_cached(account: &str, expected: Vec<u8>, calls: Arc<AtomicUsize>) {
    let deadline = Instant::now() + TEST_DEADLINE + WAIT_MARGIN;
    loop {
        let calls_for_read = Arc::clone(&calls);
        match read_with(SERVICE, account, move || {
            calls_for_read.fetch_add(1, Ordering::Relaxed);
            Ok(Some(vec![9]))
        }) {
            Ok(Some(bytes)) => {
                assert_eq!(bytes, expected);
                assert_eq!(calls.load(Ordering::Relaxed), 0);
                return;
            }
            Err(Error::CredentialStoreUnavailable { .. }) if Instant::now() < deadline => {
                std::thread::sleep(POLL_INTERVAL);
            }
            result => panic!("cached read was not served: {result:?}"),
        }
    }
}

#[test]
fn retry_replaces_a_timed_out_pending_call() {
    let _serial = RETRY_TESTS.lock().unwrap();
    let (release, held) = mpsc::channel::<()>();
    let started = Instant::now();
    slow(read_timed(RETRY_ACCOUNT, move || {
        held.recv().expect("release first read");
        Ok(Some(vec![1]))
    }));
    assert!(started.elapsed() < TEST_DEADLINE + WAIT_MARGIN);
    retry_all().expect("retry gates");
    let result =
        read_with(SERVICE, RETRY_ACCOUNT, || Ok(Some(vec![2]))).expect("fresh read after retry");
    assert_eq!(result, Some(vec![2]));
    release.send(()).expect("release first read");
}

#[test]
fn late_success_is_cached_and_served_once() {
    let _serial = RETRY_TESTS.lock().unwrap();
    let (release, held) = mpsc::channel::<()>();
    slow(read_timed(LATE_ACCOUNT, move || {
        held.recv().expect("release late read");
        Ok(Some(vec![3]))
    }));
    release.send(()).expect("release late read");
    let calls = Arc::new(AtomicUsize::new(0));
    wait_for_cached(LATE_ACCOUNT, vec![3], Arc::clone(&calls));
    retry_all().expect("retry gates");
    let calls_for_read = Arc::clone(&calls);
    let result = read_with(SERVICE, LATE_ACCOUNT, move || {
        calls_for_read.fetch_add(1, Ordering::Relaxed);
        Ok(Some(vec![9]))
    })
    .expect("next read calls store");
    assert_eq!(result, Some(vec![9]));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn stale_generation_cannot_clear_or_cache_over_the_new_gate() {
    let _serial = RETRY_TESTS.lock().unwrap();
    let (release_old, held_old) = mpsc::channel::<()>();
    slow(read_timed(STALE_ACCOUNT, move || {
        held_old.recv().expect("release old read");
        Ok(Some(vec![1]))
    }));
    retry_all().expect("retry gates");
    let (release_new, held_new) = mpsc::channel::<()>();
    let (started_new, started) = mpsc::channel::<()>();
    let reader = std::thread::spawn(move || {
        read_with(SERVICE, STALE_ACCOUNT, move || {
            started_new.send(()).expect("signal fresh read");
            held_new.recv().expect("release new read");
            Ok(Some(vec![2]))
        })
    });
    started.recv_timeout(CREDENTIAL_STORE_DEADLINE).expect("fresh read started");
    release_old.send(()).expect("release old read");
    std::thread::sleep(STALE_SETTLE);
    let old_calls = Arc::new(AtomicUsize::new(0));
    let old_calls_for_read = Arc::clone(&old_calls);
    slow(read_with(SERVICE, STALE_ACCOUNT, move || {
        old_calls_for_read.fetch_add(1, Ordering::Relaxed);
        Ok(Some(vec![9]))
    }));
    assert_eq!(old_calls.load(Ordering::Relaxed), 0);
    release_new.send(()).expect("release new read");
    let result = reader.join().expect("join fresh reader").expect("fresh read");
    assert_eq!(result, Some(vec![2]));
}

#[test]
fn explicit_retry_clears_cooldown_after_a_finished_error() {
    let _serial = RETRY_TESTS.lock().unwrap();
    const ERROR_ACCOUNT: &str = "error-account";
    let first = read_with(SERVICE, ERROR_ACCOUNT, || Err(keyring::Error::NoEntry));
    assert!(matches!(first, Err(Error::CredentialStoreUnavailable { .. })));
    let gated = read_with(SERVICE, ERROR_ACCOUNT, || Ok(Some(vec![1])));
    assert!(matches!(gated, Err(Error::CredentialStoreUnavailable { .. })));
    retry_all().expect("retry gates");
    let after_retry =
        read_with(SERVICE, ERROR_ACCOUNT, || Ok(Some(vec![1]))).expect("read after retry");
    assert_eq!(after_retry, Some(vec![1]));
}

#[test]
fn repeated_retry_does_not_spawn_unbounded_keyring_workers() {
    let _serial = RETRY_TESTS.lock().unwrap();
    const BOUNDED_ACCOUNT: &str = "bounded-account";
    let (release_old, held_old) = mpsc::channel::<()>();
    slow(read_timed(BOUNDED_ACCOUNT, move || {
        held_old.recv().expect("release old worker");
        Ok(Some(vec![1]))
    }));
    retry_all().expect("retry old worker");
    let (release_new, held_new) = mpsc::channel::<()>();
    slow(read_timed(BOUNDED_ACCOUNT, move || {
        held_new.recv().expect("release new worker");
        Ok(Some(vec![2]))
    }));
    retry_all().expect("retry new worker");
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_read = Arc::clone(&calls);
    slow(read_with(SERVICE, BOUNDED_ACCOUNT, move || {
        calls_for_read.fetch_add(1, Ordering::Relaxed);
        Ok(Some(vec![3]))
    }));
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    release_old.send(()).expect("release old worker");
    release_new.send(()).expect("release new worker");
}

const SERVICE_MISSING_ACCOUNT: &str = "service-missing-account";
const SESSION_MISSING_ACCOUNT: &str = "session-missing-account";
const SYNC_SESSION_MISSING_ACCOUNT: &str = "sync-session-missing-account";
const SOCKET_MISSING_ACCOUNT: &str = "socket-missing-account";
const AUTOLAUNCH_MISSING_ACCOUNT: &str = "autolaunch-missing-account";
const DISMISSED_PROMPT_ACCOUNT: &str = "dismissed-prompt-account";
const UNRECOGNISED_ACCOUNT: &str = "unrecognised-account";
const LOCKED_ACCOUNT: &str = "locked-account";
const SERVICE_MISSING_MESSAGE: &str = "org.freedesktop.DBus.Error.ServiceUnknown: The name org.freedesktop.secrets was not provided by any .service files";
const SESSION_MISSING_MESSAGE: &str = "no secret service provider or dbus session found";
const SYNC_SESSION_MISSING_MESSAGE: &str = "No DBus session or Secret Service provider found";
const SOCKET_MISSING_MESSAGE: &str =
    "Failed to connect to socket /run/user/1000/bus: No such file or directory";
const AUTOLAUNCH_MISSING_MESSAGE: &str =
    "Unable to autolaunch a dbus-daemon without a $DISPLAY for X11";
const DISMISSED_PROMPT_MESSAGE: &str = "Secret Service: unlock prompt was dismissed";

fn reason_of(result: shared_errors::Result<Option<Vec<u8>>>) -> CredentialStoreUnavailableReason {
    match result {
        Err(Error::CredentialStoreUnavailable { reason }) => reason,
        other => panic!("expected a credential store failure: {other:?}"),
    }
}

#[test]
fn missing_secret_service_is_named_service_missing() {
    let failure = std::io::Error::other(SERVICE_MISSING_MESSAGE);
    let reason = reason_of(read_with(SERVICE, SERVICE_MISSING_ACCOUNT, move || {
        Err(keyring::Error::PlatformFailure(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::ServiceMissing);
}

#[test]
fn missing_dbus_session_is_named_service_missing() {
    let failure = std::io::Error::other(SESSION_MISSING_MESSAGE);
    let reason = reason_of(read_with(SERVICE, SESSION_MISSING_ACCOUNT, move || {
        Err(keyring::Error::PlatformFailure(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::ServiceMissing);
}

#[test]
fn missing_sync_dbus_session_is_named_service_missing() {
    let failure = std::io::Error::other(SYNC_SESSION_MISSING_MESSAGE);
    let reason = reason_of(read_with(SERVICE, SYNC_SESSION_MISSING_ACCOUNT, move || {
        Err(keyring::Error::PlatformFailure(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::ServiceMissing);
}

#[test]
fn missing_dbus_socket_is_named_service_missing() {
    let failure = std::io::Error::other(SOCKET_MISSING_MESSAGE);
    let reason = reason_of(read_with(SERVICE, SOCKET_MISSING_ACCOUNT, move || {
        Err(keyring::Error::PlatformFailure(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::ServiceMissing);
}

#[test]
fn unavailable_dbus_autolaunch_is_named_service_missing() {
    let failure = std::io::Error::other(AUTOLAUNCH_MISSING_MESSAGE);
    let reason = reason_of(read_with(SERVICE, AUTOLAUNCH_MISSING_ACCOUNT, move || {
        Err(keyring::Error::PlatformFailure(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::ServiceMissing);
}

#[test]
fn dismissed_unlock_prompt_is_named_denied() {
    let failure = std::io::Error::other(DISMISSED_PROMPT_MESSAGE);
    let reason = reason_of(read_with(SERVICE, DISMISSED_PROMPT_ACCOUNT, move || {
        Err(keyring::Error::NoStorageAccess(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::Denied);
}

#[test]
fn unrecognised_keyring_error_is_not_reported_as_locked() {
    let reason = reason_of(read_with(SERVICE, UNRECOGNISED_ACCOUNT, || {
        Err(keyring::Error::Invalid("attribute".to_owned(), "reason".to_owned()))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::Unrecognised);
}

#[test]
fn inaccessible_storage_is_named_locked() {
    let failure = std::io::Error::other("locked");
    let reason = reason_of(read_with(SERVICE, LOCKED_ACCOUNT, move || {
        Err(keyring::Error::NoStorageAccess(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::Locked);
}

#[derive(Default)]
struct RevisionKeychain {
    bytes: Mutex<Option<Vec<u8>>>,
    reads: AtomicUsize,
    mutations: AtomicUsize,
    release: Option<Mutex<mpsc::Receiver<()>>>,
    started: Option<mpsc::Sender<()>>,
    fail: bool,
}

impl RevisionKeychain {
    fn mutate(&self, bytes: Option<Vec<u8>>) -> std::result::Result<(), keyring::Error> {
        self.mutations.fetch_add(1, Ordering::SeqCst);
        if let Some(started) = &self.started {
            started.send(()).expect("mutation started");
        }
        if let Some(release) = &self.release {
            release.lock().expect("release lock").recv().expect("release mutation");
        }
        if self.fail {
            return Err(keyring::Error::NoEntry);
        }
        *self.bytes.lock().expect("credential bytes") = bytes;
        Ok(())
    }
}

impl Keychain for RevisionKeychain {
    fn read(&self, _: &str, _: &str) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.bytes.lock().expect("credential bytes").clone())
    }

    fn write(&self, _: &str, _: &str, bytes: &[u8]) -> std::result::Result<(), keyring::Error> {
        self.mutate(Some(bytes.to_vec()))
    }

    fn delete(&self, _: &str, _: &str) -> std::result::Result<(), keyring::Error> {
        self.mutate(None)
    }
}

#[test]
fn credential_mutation_revision_changes_only_for_writes_and_deletes() {
    const ACCOUNT: &str = "mutation-revision-stable";
    let keychain = Arc::new(RevisionKeychain::default());
    let initial = mutation_revision(SERVICE, ACCOUNT).expect("initial revision");
    assert!(initial.is_some());
    assert_eq!(read_fresh_with(SERVICE, ACCOUNT, keychain.clone()).expect("first read"), None);
    assert_eq!(mutation_revision(SERVICE, ACCOUNT).expect("read revision"), initial);
    write_with(SERVICE, ACCOUNT, &[1], keychain.clone()).expect("write credential");
    let written = mutation_revision(SERVICE, ACCOUNT).expect("write revision");
    assert!(written > initial);
    assert_eq!(
        read_fresh_with(SERVICE, ACCOUNT, keychain.clone()).expect("second read"),
        Some(vec![1])
    );
    assert_eq!(mutation_revision(SERVICE, ACCOUNT).expect("second read revision"), written);
    delete_with(SERVICE, ACCOUNT, keychain.clone()).expect("delete credential");
    assert!(mutation_revision(SERVICE, ACCOUNT).expect("delete revision") > written);
    assert_eq!(keychain.reads.load(Ordering::SeqCst), 2);
    assert_eq!(keychain.mutations.load(Ordering::SeqCst), 2);
}

#[test]
fn timed_out_mutation_keeps_revision_unavailable_until_worker_finishes() {
    let _serial = RETRY_TESTS.lock().unwrap();
    const ACCOUNT: &str = "mutation-revision-timeout";
    let (release, held) = mpsc::channel();
    let (started, entered) = mpsc::channel();
    let keychain = Arc::new(RevisionKeychain {
        release: Some(Mutex::new(held)),
        started: Some(started),
        ..Default::default()
    });
    let initial = mutation_revision(SERVICE, ACCOUNT).expect("initial revision");
    assert!(initial.is_some());
    let guard = Arc::new(());
    let held_guard = Arc::downgrade(&guard);
    assert!(matches!(
        write_guarded_with_deadline(SERVICE, ACCOUNT, &[1], keychain.clone(), guard, TEST_DEADLINE),
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
    entered.recv_timeout(WAIT_MARGIN).expect("mutation entered");
    assert!(held_guard.upgrade().is_some());
    assert_eq!(mutation_revision(SERVICE, ACCOUNT).expect("pending revision"), None);
    retry_all().expect("retry timed-out mutation");
    assert_eq!(mutation_revision(SERVICE, ACCOUNT).expect("retried revision"), None);
    assert!(read_fresh_with(SERVICE, ACCOUNT, keychain.clone()).is_err());
    assert!(delete_with(SERVICE, ACCOUNT, keychain.clone()).is_err());
    assert_eq!(keychain.reads.load(Ordering::SeqCst), 0);
    assert_eq!(keychain.mutations.load(Ordering::SeqCst), 1);
    release.send(()).expect("release mutation");
    let deadline = Instant::now() + TEST_DEADLINE + WAIT_MARGIN;
    loop {
        let current = mutation_revision(SERVICE, ACCOUNT).expect("completed revision");
        if current.is_some() {
            assert!(current > initial);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(POLL_INTERVAL);
    }
    assert!(held_guard.upgrade().is_none());
    retry_all().expect("retry completed mutation");
    assert_eq!(
        read_fresh_with(SERVICE, ACCOUNT, keychain.clone()).expect("read written value"),
        Some(vec![1])
    );
    assert_eq!(keychain.reads.load(Ordering::SeqCst), 1);
}

#[test]
fn failed_mutations_advance_revision_without_keychain_reads() {
    let _serial = RETRY_TESTS.lock().unwrap();
    const ACCOUNT: &str = "mutation-revision-failure";
    let keychain = Arc::new(RevisionKeychain { fail: true, ..Default::default() });
    let initial = mutation_revision(SERVICE, ACCOUNT).expect("initial revision");
    assert!(initial.is_some());
    assert!(write_with(SERVICE, ACCOUNT, &[1], keychain.clone()).is_err());
    let failed_write = mutation_revision(SERVICE, ACCOUNT).expect("failed write revision");
    assert!(failed_write > initial);
    retry_all().expect("retry failed write");
    assert!(delete_with(SERVICE, ACCOUNT, keychain.clone()).is_err());
    assert!(mutation_revision(SERVICE, ACCOUNT).expect("failed delete revision") > failed_write);
    assert_eq!(keychain.reads.load(Ordering::SeqCst), 0);
    assert_eq!(keychain.mutations.load(Ordering::SeqCst), 2);
}

#[test]
fn jira_peer_mutations_change_revision_without_keychain_reads() {
    let keychain = Arc::new(RevisionKeychain::default());
    let primary = OsJiraCredentialStore::with_keychain(keychain.clone());
    let peer = OsJiraCredentialStore::with_keychain(keychain.clone());
    let connection = ValidatedTrackerConnection::new(&shared_types::TrackerConnection {
        connection_id: "jira-peer-mutation-revision".into(),
        base_url: "https://mutation-revision.atlassian.net/".into(),
        label: "Mutation revision".into(),
        source: shared_types::TrackerSource::Jira,
    })
    .expect("validated connection");
    let initial = primary.mutation_revision(&connection).expect("initial revision");
    assert!(initial.is_some());
    peer.save(
        &connection,
        &JiraCredential::new(
            "fixture@example.com",
            ApiToken::new("fixture-token").expect("fixture token"),
        )
        .expect("fixture credential"),
    )
    .expect("save peer credential");
    let saved = primary.mutation_revision(&connection).expect("saved revision");
    assert!(saved > initial);
    assert!(primary.load(&connection).expect("read saved credential").is_some());
    assert_eq!(primary.mutation_revision(&connection).expect("read revision"), saved);
    peer.disconnect(&connection).expect("delete peer credential");
    assert!(primary.mutation_revision(&connection).expect("deleted revision") > saved);
    assert_eq!(keychain.reads.load(Ordering::SeqCst), 1);
    assert_eq!(keychain.mutations.load(Ordering::SeqCst), 2);
}

const SLOW_KEYCHAIN_ACCOUNT: &str = "slow-keychain-account";
const SLOW_NO_COOLDOWN_ACCOUNT: &str = "slow-no-cooldown-account";
const PROMPT_REQUIRED_ACCOUNT: &str = "prompt-required-account";
const PROMPT_REQUIRED_MESSAGE: &str = "user interaction is required";
const SLOW_READ_LATENCY: Duration = TEST_DEADLINE.saturating_add(WAIT_MARGIN);
const SLOW_READ_SETTLE: Duration = Duration::from_millis(1_000);

#[test]
fn keyring_call_slower_than_the_deadline_is_slow_not_a_prompt() {
    let _serial = RETRY_TESTS.lock().unwrap();
    let started = Instant::now();
    let reason = reason_of(read_timed(SLOW_KEYCHAIN_ACCOUNT, || {
        std::thread::sleep(SLOW_READ_LATENCY);
        Ok(Some(vec![7]))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::Slow);
    assert_ne!(reason, CredentialStoreUnavailableReason::PromptPending);
    assert!(started.elapsed() < SLOW_READ_LATENCY);
}

#[test]
fn slow_keyring_call_opens_no_cooldown_window() {
    let _serial = RETRY_TESTS.lock().unwrap();
    slow(read_timed(SLOW_NO_COOLDOWN_ACCOUNT, || {
        std::thread::sleep(SLOW_READ_LATENCY);
        Ok(Some(vec![7]))
    }));
    std::thread::sleep(SLOW_READ_SETTLE);
    let retried = read_with(SERVICE, SLOW_NO_COOLDOWN_ACCOUNT, || Ok(Some(vec![8])))
        .expect("retry after a slow read is not refused");
    assert_eq!(retried, Some(vec![7]));
}

#[test]
fn platform_interaction_error_is_still_a_prompt() {
    let failure = std::io::Error::other(PROMPT_REQUIRED_MESSAGE);
    let reason = reason_of(read_with(SERVICE, PROMPT_REQUIRED_ACCOUNT, move || {
        Err(keyring::Error::PlatformFailure(Box::new(failure)))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::PromptPending);
}
