use providers::credential_store::{
    CREDENTIAL_STORE_DEADLINE, Keychain, answer_count, read_fresh_with, still_waiting, write_with,
};
use shared_errors::{CredentialStoreUnavailableReason, Error};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const SERVICE: &str = "credential-store-waiters-test";
const ACCOUNT: &str = "pending-write";
const POLL: Duration = Duration::from_millis(10);

struct HeldWrite {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Keychain for HeldWrite {
    fn read(&self, _: &str, _: &str) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
        Ok(None)
    }

    fn write(&self, _: &str, _: &str, _: &[u8]) -> std::result::Result<(), keyring::Error> {
        self.started.send(()).expect("write started");
        self.release.lock().expect("release lock").recv().expect("released");
        Ok(())
    }

    fn delete(&self, _: &str, _: &str) -> std::result::Result<(), keyring::Error> {
        Ok(())
    }
}

#[test]
fn a_caller_refused_for_a_pending_write_hears_when_it_ends_in_time() {
    let (started, has_started) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let keychain = Arc::new(HeldWrite { started, release: Mutex::new(held) });
    let writing = {
        let keychain = Arc::clone(&keychain);
        std::thread::spawn(move || write_with(SERVICE, ACCOUNT, b"secret", keychain))
    };
    has_started.recv_timeout(CREDENTIAL_STORE_DEADLINE).expect("write started");
    let answers = answer_count();
    assert!(matches!(
        read_fresh_with(SERVICE, ACCOUNT, keychain),
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
    assert!(still_waiting().expect("keychain state"));

    release.send(()).expect("answer the keychain");
    writing.join().expect("writer").expect("write in time");

    let give_up = Instant::now() + CREDENTIAL_STORE_DEADLINE;
    while answer_count() == answers || still_waiting().expect("keychain state") {
        assert!(Instant::now() < give_up, "the answer was not announced");
        std::thread::sleep(POLL);
    }
}
