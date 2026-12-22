use providers::credential_store::{
    CREDENTIAL_STORE_DEADLINE, read_with, read_with_deadline, retry_all,
};
use shared_errors::{CredentialStoreUnavailableReason, Error};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const SERVICE: &str = "credential-store-test";
const STALE_ACCOUNT: &str = "stale-account";
const WAIT_MARGIN: Duration = Duration::from_millis(500);
const TEST_DEADLINE: Duration = Duration::from_millis(50);
const STALE_SETTLE: Duration = Duration::from_millis(200);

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
    slow(read_timed(STALE_ACCOUNT, move || {
        old_calls_for_read.fetch_add(1, Ordering::Relaxed);
        Ok(Some(vec![9]))
    }));
    assert_eq!(old_calls.load(Ordering::Relaxed), 0);
    release_new.send(()).expect("release new read");
    let result = reader.join().expect("join fresh reader").expect("fresh read");
    assert_eq!(result, Some(vec![2]));
}

fn reason_of(result: shared_errors::Result<Option<Vec<u8>>>) -> CredentialStoreUnavailableReason {
    match result {
        Err(Error::CredentialStoreUnavailable { reason }) => reason,
        other => panic!("expected a credential store failure: {other:?}"),
    }
}

fn assert_platform_reason(
    account: &str,
    failure: impl Fn() -> Box<dyn std::error::Error + Send + Sync>,
    expected: CredentialStoreUnavailableReason,
) {
    for (index, wrap) in
        [keyring::Error::PlatformFailure, keyring::Error::NoStorageAccess].into_iter().enumerate()
    {
        let error = wrap(failure());
        let reason =
            reason_of(read_with(SERVICE, &format!("{account}-{index}"), move || Err(error)));
        assert_eq!(reason, expected, "{account}, wrapper {index}");
    }
}

#[test]
fn error_messages_cannot_impersonate_platform_errors() {
    for message in [
        "locked",
        "cancelled",
        "denied",
        "-128",
        "-25308",
        "approval",
        "interaction",
        "ServiceUnknown",
        "prompt dismissed",
    ] {
        assert_platform_reason(
            message,
            || Box::new(std::io::Error::other(message)),
            CredentialStoreUnavailableReason::Unrecognised,
        );
    }
    let reason = reason_of(read_with(SERVICE, "invalid-with-platform-text", || {
        Err(keyring::Error::Invalid("locked".into(), "cancelled".into()))
    }));
    assert_eq!(reason, CredentialStoreUnavailableReason::Unrecognised);
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
#[test]
fn secret_service_errors_have_typed_outcomes() {
    use CredentialStoreUnavailableReason::{Denied, Locked, Unrecognised};
    use dbus_secret_service::Error as Failure;

    for (name, failure, expected) in [
        ("typed-locked", (|| Failure::Locked) as fn() -> Failure, Locked),
        ("typed-prompt-dismissed", || Failure::Prompt, Denied),
        ("typed-no-result", || Failure::NoResult, Unrecognised),
        ("typed-parse", || Failure::Parse, Unrecognised),
        ("typed-path", || Failure::Path("locked cancelled -128".into()), Unrecognised),
    ] {
        assert_platform_reason(name, || Box::new(failure()), expected);
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
#[test]
fn dbus_service_failures_use_names_instead_of_localized_messages() {
    use CredentialStoreUnavailableReason::{Denied, Locked, ServiceMissing};

    for (name, expected) in [
        ("DBus.Error.ServiceUnknown", ServiceMissing),
        ("DBus.Error.NameHasNoOwner", ServiceMissing),
        ("DBus.Error.NoServer", ServiceMissing),
        ("DBus.Error.FileNotFound", ServiceMissing),
        ("DBus.Error.NotSupported", ServiceMissing),
        ("DBus.Error.AccessDenied", Denied),
        ("Secret.Error.IsLocked", Locked),
    ] {
        assert_platform_reason(
            &format!("dbus-{name}"),
            || {
                Box::new(dbus_secret_service::Error::Dbus(dbus::Error::new_custom(
                    format!("org.freedesktop.{name}"),
                    "Dienst nicht verfügbar",
                )))
            },
            expected,
        );
    }
    assert_platform_reason(
        "dbus-unrecognised",
        || {
            Box::new(dbus_secret_service::Error::Dbus(dbus::Error::new_failed(
                "ServiceUnknown locked cancelled",
            )))
        },
        CredentialStoreUnavailableReason::Unrecognised,
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_status_codes_have_typed_outcomes() {
    use CredentialStoreUnavailableReason::{Denied, Locked, PromptPending, Unrecognised};

    for (code, expected) in
        [(-128, Denied), (-25308, Locked), (-25315, PromptPending), (-50, Unrecognised)]
    {
        assert_platform_reason(
            &format!("macos-status-{code}"),
            || Box::new(security_framework::base::Error::from_code(code)),
            expected,
        );
    }
}

const SHARED_ACCOUNT: &str = "shared-account";

#[test]
fn a_read_beside_a_running_read_waits_for_it() {
    let _serial = RETRY_TESTS.lock().unwrap();
    let (release, held) = mpsc::channel::<()>();
    let (started, running) = mpsc::channel::<()>();
    let first = std::thread::spawn(move || {
        read_with(SERVICE, SHARED_ACCOUNT, move || {
            started.send(()).expect("signal first read");
            held.recv().expect("release first read");
            Ok(Some(vec![1]))
        })
    });
    running.recv_timeout(CREDENTIAL_STORE_DEADLINE).expect("first read started");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(STALE_SETTLE);
        release.send(()).expect("release first read");
    });
    let second = read_with(SERVICE, SHARED_ACCOUNT, || Ok(Some(vec![1]))).expect("second read");
    assert_eq!(second, Some(vec![1]));
    releaser.join().expect("join releaser");
    first.join().expect("join first reader").expect("first read");
}

const REFUSED_ACCOUNT: &str = "refused-account";

#[test]
fn a_read_waiting_on_a_refused_read_gets_the_refusal_without_asking_again() {
    let _serial = RETRY_TESTS.lock().unwrap();
    let (release, held) = mpsc::channel::<()>();
    let (started, running) = mpsc::channel::<()>();
    let first = std::thread::spawn(move || {
        read_with(SERVICE, REFUSED_ACCOUNT, move || {
            started.send(()).expect("signal first read");
            held.recv().expect("release first read");
            Err(keyring::Error::NoEntry)
        })
    });
    running.recv_timeout(CREDENTIAL_STORE_DEADLINE).expect("first read started");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(STALE_SETTLE);
        release.send(()).expect("release first read");
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let second = reason_of(read_with(SERVICE, REFUSED_ACCOUNT, move || {
        counted.fetch_add(1, Ordering::Relaxed);
        Ok(None)
    }));
    assert_eq!(second, CredentialStoreUnavailableReason::Unrecognised);
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    releaser.join().expect("join releaser");
    assert_eq!(reason_of(first.join().expect("join first reader")), second);
}

const SLOW_KEYCHAIN_ACCOUNT: &str = "slow-keychain-account";
const SLOW_READ_LATENCY: Duration = TEST_DEADLINE.saturating_add(WAIT_MARGIN);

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
