use std::sync::mpsc;
use std::time::{Duration, Instant};

use providers::credential_store::{CREDENTIAL_STORE_DEADLINE, read_with, retry_all};
use shared_errors::{CredentialStoreUnavailableReason, Error};

const SERVICE: &str = "credential-store-test";
const OTHER_SERVICE: &str = "credential-store-other-service";
const ACCOUNT: &str = "slow-account";
const WAIT_MARGIN: Duration = Duration::from_millis(500);

#[test]
fn slow_store_times_out_and_later_reads_fail_fast_without_a_second_call() {
    let (release, held) = mpsc::channel::<()>();
    let started = Instant::now();
    let first = read_with(SERVICE, ACCOUNT, move || {
        let _ = held.recv();
        Ok(Some(vec![1]))
    });
    assert!(matches!(
        first,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending,
        })
    ));
    assert!(started.elapsed() < CREDENTIAL_STORE_DEADLINE + WAIT_MARGIN);

    let second_started = Instant::now();
    let second = read_with(OTHER_SERVICE, ACCOUNT, || -> Result<_, keyring::Error> {
        panic!("the gated read must not start")
    });
    assert!(matches!(
        second,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending,
        })
    ));
    assert!(second_started.elapsed() < WAIT_MARGIN);
    release.send(()).unwrap();
}

#[test]
fn explicit_retry_clears_cooldown_after_a_finished_read() {
    const RETRY_ACCOUNT: &str = "retry-account";
    let first = read_with(SERVICE, RETRY_ACCOUNT, || Err(keyring::Error::NoEntry));
    assert!(matches!(first, Err(Error::CredentialStoreUnavailable { .. })));
    let gated = read_with(SERVICE, RETRY_ACCOUNT, || Ok(Some(vec![1])));
    assert!(matches!(gated, Err(Error::CredentialStoreUnavailable { .. })));
    retry_all().unwrap();
    let after_retry = read_with(SERVICE, RETRY_ACCOUNT, || Ok(Some(vec![1]))).unwrap();
    assert_eq!(after_retry, Some(vec![1]));
}
