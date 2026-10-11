use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use providers::credential_store::{CREDENTIAL_STORE_DEADLINE, read_with, retry_all};
use shared_errors::{CredentialStoreUnavailableReason, Error};

const SERVICE: &str = "credential-store-test";
const RETRY_ACCOUNT: &str = "retry-account";
const LATE_ACCOUNT: &str = "late-account";
const STALE_ACCOUNT: &str = "stale-account";
const WAIT_MARGIN: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
static RETRY_TESTS: Mutex<()> = Mutex::new(());

fn prompt_pending(result: shared_errors::Result<Option<Vec<u8>>>) {
    assert!(matches!(
        result,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending,
        })
    ));
}

fn wait_for_cached(account: &str, expected: Vec<u8>, calls: Arc<AtomicUsize>) {
    let deadline = Instant::now() + CREDENTIAL_STORE_DEADLINE + WAIT_MARGIN;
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
    prompt_pending(read_with(SERVICE, RETRY_ACCOUNT, move || {
        held.recv().expect("release first read");
        Ok(Some(vec![1]))
    }));
    assert!(started.elapsed() < CREDENTIAL_STORE_DEADLINE + WAIT_MARGIN);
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
    prompt_pending(read_with(SERVICE, LATE_ACCOUNT, move || {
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
    prompt_pending(read_with(SERVICE, STALE_ACCOUNT, move || {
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
    std::thread::sleep(WAIT_MARGIN);
    let old_calls = Arc::new(AtomicUsize::new(0));
    let old_calls_for_read = Arc::clone(&old_calls);
    prompt_pending(read_with(SERVICE, STALE_ACCOUNT, move || {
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
    prompt_pending(read_with(SERVICE, BOUNDED_ACCOUNT, move || {
        held_old.recv().expect("release old worker");
        Ok(Some(vec![1]))
    }));
    retry_all().expect("retry old worker");
    let (release_new, held_new) = mpsc::channel::<()>();
    prompt_pending(read_with(SERVICE, BOUNDED_ACCOUNT, move || {
        held_new.recv().expect("release new worker");
        Ok(Some(vec![2]))
    }));
    retry_all().expect("retry new worker");
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_read = Arc::clone(&calls);
    prompt_pending(read_with(SERVICE, BOUNDED_ACCOUNT, move || {
        calls_for_read.fetch_add(1, Ordering::Relaxed);
        Ok(Some(vec![3]))
    }));
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    release_old.send(()).expect("release old worker");
    release_new.send(()).expect("release new worker");
}
