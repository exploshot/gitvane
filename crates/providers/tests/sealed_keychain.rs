use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use providers::credential_store::{
    CREDENTIAL_STORE_DEADLINE, DEVICE_KEY_SERVICE, Keychain, SIGN_IN_KEY_ACCOUNT,
    SIGN_IN_KEY_SERVICE, SealedKeychain, answer_count, ask_again, read_fresh_with, still_waiting,
};
use providers::former_names::{FORMER_DEVICE_KEY_SERVICE, RENAMED_SERVICES};
use shared_errors::{CredentialStoreUnavailableReason, Error};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const SERVICE: &str = "dev.gitvane.sealed-test";
const ACCOUNTS: usize = 12;
const FILE_NAME: &str = "sign-ins.sealed";
const HEADER_BYTES: usize = 45;
const NONCE_AT: usize = 5;
const PREFIX_BYTES: usize = 5;
const ID_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;
const LENGTH_BYTES: usize = 4;
const MOVE_OPERATIONS: usize = 6;
const DEVICE_MOVE_OPERATIONS: usize = 6;
const RENAMED_MOVE_OPERATIONS: usize = 8;
const POLL: Duration = Duration::from_millis(10);

type Outcome<T> = std::result::Result<T, keyring::Error>;

#[derive(Default)]
struct Entries {
    values: HashMap<(String, String), Vec<u8>>,
    remaining: Option<usize>,
    key_reads: usize,
    refuse_key: bool,
    held_key: Option<mpsc::Receiver<()>>,
    calls: Vec<(Call, String)>,
    remove_on_read: Option<(String, PathBuf)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    Read,
    Delete,
}

#[derive(Default)]
struct StandIn(Mutex<Entries>);

fn refusal() -> keyring::Error {
    keyring::Error::Invalid("refused".into(), "refused".into())
}

impl StandIn {
    fn step(&self) -> Outcome<std::sync::MutexGuard<'_, Entries>> {
        let mut entries = self.0.lock().expect("entries");
        match entries.remaining {
            Some(0) => return Err(refusal()),
            Some(left) => entries.remaining = Some(left - 1),
            None => {}
        }
        Ok(entries)
    }

    fn put(&self, service: &str, account: &str, bytes: &[u8]) {
        let mut entries = self.0.lock().expect("entries");
        entries.values.insert((service.to_owned(), account.to_owned()), bytes.to_vec());
    }

    fn get(&self, service: &str, account: &str) -> Option<Vec<u8>> {
        let entries = self.0.lock().expect("entries");
        entries.values.get(&(service.to_owned(), account.to_owned())).cloned()
    }

    fn remove(&self, service: &str, account: &str) {
        let mut entries = self.0.lock().expect("entries");
        entries.values.remove(&(service.to_owned(), account.to_owned()));
    }

    fn set(&self, change: impl FnOnce(&mut Entries)) {
        change(&mut self.0.lock().expect("entries"));
    }

    fn calls(&self, call: Call, service: &str) -> usize {
        let entries = self.0.lock().expect("entries");
        entries.calls.iter().filter(|(made, to)| *made == call && to == service).count()
    }

    fn key_reads(&self) -> usize {
        self.0.lock().expect("entries").key_reads
    }
}

impl Keychain for StandIn {
    fn read(&self, service: &str, account: &str) -> Outcome<Option<Vec<u8>>> {
        let held = {
            let mut entries = self.step()?;
            entries.calls.push((Call::Read, service.to_owned()));
            if let Some((watched, path)) = &entries.remove_on_read
                && watched == service
            {
                std::fs::remove_file(path).expect("removed");
                entries.remove_on_read = None;
            }
            if service == SIGN_IN_KEY_SERVICE {
                entries.key_reads += 1;
                if entries.refuse_key {
                    return Err(refusal());
                }
                entries.held_key.take()
            } else {
                None
            }
        };
        if let Some(held) = held {
            held.recv().expect("released");
        }
        Ok(self.get(service, account))
    }

    fn write(&self, service: &str, account: &str, bytes: &[u8]) -> Outcome<()> {
        let mut entries = self.step()?;
        entries.values.insert((service.to_owned(), account.to_owned()), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Outcome<()> {
        let mut entries = self.step()?;
        entries.calls.push((Call::Delete, service.to_owned()));
        entries.values.remove(&(service.to_owned(), account.to_owned()));
        Ok(())
    }
}

struct Fixture {
    directory: tempfile::TempDir,
    keychain: Arc<StandIn>,
}

impl Fixture {
    fn new() -> Self {
        Self { directory: tempfile::tempdir().expect("directory"), keychain: Arc::default() }
    }

    fn path(&self) -> PathBuf {
        self.directory.path().join(FILE_NAME)
    }

    fn program(&self) -> SealedKeychain {
        SealedKeychain::new(self.keychain.clone(), self.path())
    }

    fn file(&self) -> Vec<u8> {
        std::fs::read(self.path()).expect("sign-in file")
    }
}

fn accounts() -> Vec<String> {
    (0..ACCOUNTS).map(|number| format!("account-{number}")).collect()
}

fn value(program: &SealedKeychain, account: &str) -> Option<Vec<u8>> {
    program.read(SERVICE, account).expect("sign-in")
}

fn reason(program: SealedKeychain, account: &str) -> CredentialStoreUnavailableReason {
    match read_fresh_with(SERVICE, account, Arc::new(program)) {
        Err(Error::CredentialStoreUnavailable { reason }) => reason,
        other => panic!("expected a credential store failure: {other:?}"),
    }
}

#[test]
fn a_move_interrupted_after_any_step_keeps_the_sign_in() {
    for allowed in 0..=MOVE_OPERATIONS {
        let fixture = Fixture::new();
        fixture.keychain.put(SERVICE, "moving", b"token");
        fixture.keychain.set(|entries| entries.remaining = Some(allowed));
        let interrupted = fixture.program().read(SERVICE, "moving");
        if let Ok(found) = interrupted {
            assert_eq!(found.as_deref(), Some(b"token".as_slice()), "after {allowed}");
        }
        fixture.keychain.set(|entries| entries.remaining = None);
        let found = value(&fixture.program(), "moving");
        assert_eq!(found.as_deref(), Some(b"token".as_slice()), "after {allowed}");
    }
}

#[test]
fn two_programs_move_every_sign_in_once() {
    let fixture = Fixture::new();
    let names = accounts();
    for name in &names {
        fixture.keychain.put(SERVICE, name, name.as_bytes());
    }
    let programs = [fixture.program(), fixture.program()];
    std::thread::scope(|scope| {
        for program in &programs {
            scope.spawn(|| {
                for name in &names {
                    assert_eq!(value(program, name), Some(name.clone().into_bytes()));
                }
            });
        }
    });
    let later = fixture.program();
    assert_eq!(names.len(), accounts().len());
    for name in &names {
        assert_eq!(value(&later, name), Some(name.clone().into_bytes()));
        assert_eq!(fixture.keychain.get(SERVICE, name), None);
    }
}

#[test]
fn a_removed_sign_in_does_not_come_back_from_an_old_entry() {
    let fixture = Fixture::new();
    fixture.keychain.put(SERVICE, "leaving", b"token");
    let first = fixture.program();
    let second = fixture.program();
    assert!(value(&second, "leaving").is_some());
    first.delete(SERVICE, "leaving").expect("removed");
    fixture.keychain.put(SERVICE, "leaving", b"stale");
    assert_eq!(value(&second, "leaving"), None);
    assert_eq!(value(&fixture.program(), "leaving"), None);
}

#[test]
fn many_accounts_ask_for_the_key_once() {
    let fixture = Fixture::new();
    let names = accounts();
    let writer = fixture.program();
    for name in &names {
        writer.write(SERVICE, name, name.as_bytes()).expect("saved");
    }
    let before = fixture.keychain.key_reads();
    let reader = fixture.program();
    for name in &names {
        assert_eq!(value(&reader, name), Some(name.clone().into_bytes()));
    }
    assert_eq!(fixture.keychain.key_reads() - before, 1);
    let clear = fixture.file();
    assert!(!clear.windows(SERVICE.len()).any(|window| window == SERVICE.as_bytes()));
}

#[test]
fn a_refused_question_is_asked_again_only_on_request() {
    let fixture = Fixture::new();
    fixture.program().write(SERVICE, "refused", b"token").expect("saved");
    let before = fixture.keychain.key_reads();
    fixture.keychain.set(|entries| entries.refuse_key = true);
    let program = fixture.program();
    let names = accounts();
    for name in &names {
        assert!(program.read(SERVICE, name).is_err());
    }
    assert_eq!(fixture.keychain.key_reads() - before, 1);
    fixture.keychain.set(|entries| entries.refuse_key = false);
    ask_again().expect("ask again");
    assert_eq!(value(&program, "refused"), Some(b"token".to_vec()));
}

#[test]
fn a_late_answer_is_announced_and_read() {
    let fixture = Fixture::new();
    fixture.program().write(SERVICE, "late", b"token").expect("saved");
    let (release, held) = mpsc::channel();
    fixture.keychain.set(|entries| entries.held_key = Some(held));
    let program = Arc::new(fixture.program());
    let answers = answer_count();
    assert!(matches!(
        read_fresh_with(SERVICE, "late", program.clone()),
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
    release.send(()).expect("answer");
    let give_up = Instant::now() + CREDENTIAL_STORE_DEADLINE;
    while answer_count() == answers || still_waiting().expect("keychain state") {
        assert!(Instant::now() < give_up, "the answer was not announced");
        std::thread::sleep(POLL);
    }
    let found = read_fresh_with(SERVICE, "late", program).expect("read");
    assert_eq!(found, Some(b"token".to_vec()));
}

#[test]
fn a_missing_key_leaves_the_file_until_it_is_set_aside() {
    let fixture = Fixture::new();
    fixture.program().write(SERVICE, "orphan", b"token").expect("saved");
    fixture.keychain.remove(SIGN_IN_KEY_SERVICE, SIGN_IN_KEY_ACCOUNT);
    let sealed = fixture.file();
    assert_eq!(reason(fixture.program(), "orphan"), CredentialStoreUnavailableReason::Unopenable);
    assert_eq!(fixture.file(), sealed);
    let program = fixture.program();
    let moved = program.set_unopened_aside().expect("set aside");
    let aside = fixture.directory.path().join(format!("{FILE_NAME}.aside-1"));
    assert_eq!(moved, Some(aside.clone()));
    assert_eq!(std::fs::read(aside).expect("old file"), sealed);
    assert_eq!(value(&program, "orphan"), None);
}

#[test]
fn a_save_leaves_an_unopened_file_until_the_user_sets_it_aside() {
    let fixture = Fixture::new();
    fixture.program().write(SERVICE, "again", b"old").expect("saved");
    fixture.keychain.put(SIGN_IN_KEY_SERVICE, SIGN_IN_KEY_ACCOUNT, &[7; 32]);
    let sealed = fixture.file();
    let program = fixture.program();
    assert!(program.write(SERVICE, "again", b"new").is_err());
    assert_eq!(fixture.file(), sealed);
    program.set_unopened_aside().expect("set aside");
    program.write(SERVICE, "again", b"new").expect("signed in");
    let aside = fixture.directory.path().join(format!("{FILE_NAME}.aside-1"));
    assert_eq!(std::fs::read(aside).expect("old file"), sealed);
    assert_eq!(value(&program, "again"), Some(b"new".to_vec()));
}

#[test]
fn a_changed_or_cut_file_is_refused_and_kept() {
    let fixture = Fixture::new();
    fixture.program().write(SERVICE, "damaged", b"token").expect("saved");
    let sealed = fixture.file();
    let flipped = [NONCE_AT, HEADER_BYTES - 1, HEADER_BYTES, sealed.len() - 1].map(|at| {
        let mut bytes = sealed.clone();
        bytes[at] ^= 1;
        bytes
    });
    let cut = [0, PREFIX_BYTES, HEADER_BYTES, sealed.len() - 1].map(|to| sealed[..to].to_vec());
    let damaged: Vec<_> = flipped.into_iter().chain(cut).collect();
    assert!(damaged.len() >= 2);
    for bytes in damaged {
        std::fs::write(fixture.path(), &bytes).expect("damage");
        assert!(fixture.program().read(SERVICE, "damaged").is_err());
        assert_eq!(fixture.file(), bytes);
    }
}

#[test]
fn a_newer_file_is_never_moved() {
    let fixture = Fixture::new();
    fixture.program().write(SERVICE, "newer", b"token").expect("saved");
    let mut newer = fixture.file();
    newer[PREFIX_BYTES - 1] += 1;
    std::fs::write(fixture.path(), &newer).expect("newer");
    assert!(fixture.program().write(SERVICE, "newer", b"other").is_err());
    assert!(fixture.program().set_unopened_aside().is_err());
    assert_eq!(fixture.file(), newer);
}

#[test]
fn a_record_under_another_name_is_refused() {
    let fixture = Fixture::new();
    let writer = fixture.program();
    writer.write(SERVICE, "first", b"token-a").expect("saved");
    writer.write(SERVICE, "second", b"token-b").expect("saved");
    let sealed = fixture.file();
    let mut body = sealed[HEADER_BYTES..].to_vec();
    let record = body.len() / 2;
    assert!(record > ID_BYTES + NONCE_BYTES + LENGTH_BYTES);
    for offset in ID_BYTES..record {
        body.swap(offset, record + offset);
    }
    let key = fixture.keychain.get(SIGN_IN_KEY_SERVICE, SIGN_IN_KEY_ACCOUNT).expect("key");
    let nonce =
        <[u8; NONCE_BYTES]>::try_from(&sealed[NONCE_AT..NONCE_AT + NONCE_BYTES]).expect("nonce");
    let aad = [&sealed[..PREFIX_BYTES], &body].concat();
    let tag = XChaCha20Poly1305::new_from_slice(&key)
        .expect("cipher")
        .encrypt(&XNonce::from(nonce), Payload { msg: &[], aad: &aad })
        .expect("tag");
    let forged = [&sealed[..NONCE_AT + NONCE_BYTES], &tag, &body].concat();
    std::fs::write(fixture.path(), forged).expect("forged");
    assert_eq!(reason(fixture.program(), "first"), CredentialStoreUnavailableReason::Unopenable);
}

#[test]
fn the_device_key_survives_every_interruption() {
    for allowed in 0..=DEVICE_MOVE_OPERATIONS {
        let fixture = Fixture::new();
        fixture.keychain.put(FORMER_DEVICE_KEY_SERVICE, "device", b"device-key");
        fixture.keychain.set(|entries| entries.remaining = Some(allowed));
        let interrupted = fixture.program().read(DEVICE_KEY_SERVICE, "device");
        if let Ok(found) = interrupted {
            assert_eq!(found.as_deref(), Some(b"device-key".as_slice()), "after {allowed}");
        }
        fixture.keychain.set(|entries| entries.remaining = None);
        let found = fixture.program().read(DEVICE_KEY_SERVICE, "device").expect("device key");
        assert_eq!(found.as_deref(), Some(b"device-key".as_slice()), "after {allowed}");
        assert!(!fixture.path().exists());
    }
}

#[test]
fn a_move_reads_and_deletes_each_old_entry_once() {
    let fixture = Fixture::new();
    fixture.keychain.put(SERVICE, "counted", b"token");
    fixture.keychain.put(FORMER_DEVICE_KEY_SERVICE, "device", b"device-key");
    let program = fixture.program();
    assert!(value(&program, "counted").is_some());
    assert!(value(&program, "counted").is_some());
    for _ in 0..2 {
        assert!(program.read(DEVICE_KEY_SERVICE, "device").expect("device key").is_some());
    }
    for service in [SERVICE, FORMER_DEVICE_KEY_SERVICE] {
        assert_eq!(fixture.keychain.calls(Call::Read, service), 1, "{service}");
        assert_eq!(fixture.keychain.calls(Call::Delete, service), 1, "{service}");
    }
}

#[test]
fn a_file_set_aside_during_a_move_is_not_written_with_the_held_key() {
    let fixture = Fixture::new();
    let program = fixture.program();
    program.write(SERVICE, "other", b"token").expect("saved");
    fixture.keychain.put(SERVICE, "vanishing", b"token");
    fixture.keychain.set(|entries| {
        entries.remove_on_read = Some((SERVICE.to_owned(), fixture.path()));
    });
    assert_eq!(value(&program, "vanishing"), Some(b"token".to_vec()));
    assert!(!fixture.path().exists());
    assert_eq!(fixture.keychain.get(SERVICE, "vanishing"), Some(b"token".to_vec()));
    assert_eq!(value(&program, "vanishing"), Some(b"token".to_vec()));
    assert_eq!(fixture.keychain.get(SERVICE, "vanishing"), None);
}

#[test]
fn two_programs_creating_the_device_key_end_with_one() {
    let fixture = Fixture::new();
    let barrier = std::sync::Barrier::new(2);
    let programs = [(fixture.program(), b"first-key"), (fixture.program(), b"other-key")];
    let held: Vec<_> = std::thread::scope(|scope| {
        let running: Vec<_> = programs
            .iter()
            .map(|(program, own)| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let found = program.read(DEVICE_KEY_SERVICE, "device").expect("device key");
                    assert_eq!(found, None);
                    barrier.wait();
                    program.write(DEVICE_KEY_SERVICE, "device", *own).expect("created");
                    program.read(DEVICE_KEY_SERVICE, "device").expect("read back")
                })
            })
            .collect();
        running.into_iter().map(|thread| thread.join().expect("program")).collect()
    });
    assert_eq!(held.len(), programs.len());
    assert!(held[0].is_some());
    assert_eq!(held[0], held[1]);
}

const SCOPE: &str = ":github|https://api.github.com:443";

fn renamed() -> Vec<(String, String)> {
    let pairs: Vec<_> = RENAMED_SERVICES
        .iter()
        .flat_map(|(former, current)| {
            ["", SCOPE].map(|scope| (format!("{former}{scope}"), format!("{current}{scope}")))
        })
        .collect();
    assert!(pairs.len() >= 12);
    pairs
}

fn old_program_saves(fixture: &Fixture, former: &str, bytes: &[u8]) {
    fixture.program().write(former, "user", bytes).expect("saved under the former name");
}

fn found(fixture: &Fixture, service: &str) -> Option<Vec<u8>> {
    fixture.program().read(service, "user").expect("sign-in")
}

#[test]
fn a_sealed_sign_in_moves_to_the_new_name() {
    for (former, current) in renamed() {
        let fixture = Fixture::new();
        old_program_saves(&fixture, &former, b"token");
        assert_eq!(found(&fixture, &current), Some(b"token".to_vec()), "{current}");
        assert_eq!(found(&fixture, &former), None, "{former}");
    }
}

#[test]
fn a_former_record_beside_a_new_one_is_the_newer_one() {
    for (former, current) in renamed() {
        let fixture = Fixture::new();
        fixture.program().write(&current, "user", b"first").expect("saved");
        old_program_saves(&fixture, &former, b"refreshed");
        assert_eq!(found(&fixture, &current), Some(b"refreshed".to_vec()), "{current}");
        assert_eq!(found(&fixture, &former), None, "{former}");
    }
}

#[test]
fn a_sign_out_under_the_new_name_outlasts_a_former_record() {
    for (former, current) in renamed() {
        let fixture = Fixture::new();
        fixture.program().delete(&current, "user").expect("signed out");
        old_program_saves(&fixture, &former, b"older");
        assert_eq!(found(&fixture, &current), None, "{current}");
    }
}

#[test]
fn a_stale_keychain_entry_cannot_become_a_former_record_again() {
    let (former, current) = renamed().remove(0);
    let fixture = Fixture::new();
    old_program_saves(&fixture, &former, b"token");
    assert!(found(&fixture, &current).is_some());
    fixture.keychain.put(&former, "user", b"stale");
    assert_eq!(found(&fixture, &former), None);
    assert_eq!(found(&fixture, &current), Some(b"token".to_vec()));
}

#[test]
fn a_failed_write_still_answers_with_the_readable_sign_in() {
    let (former, current) = renamed().remove(0);
    for first in [None, Some(b"first".as_slice())] {
        let fixture = Fixture::new();
        if let Some(first) = first {
            fixture.program().write(&current, "user", first).expect("saved");
        }
        old_program_saves(&fixture, &former, b"token");
        let sealed = fixture.file();
        let lock = std::fs::read_dir(fixture.directory.path())
            .expect("directory")
            .map(|entry| entry.expect("entry").path())
            .find(|path| path.to_string_lossy().contains(".lock-"))
            .expect("lock file");
        let blocker = fixture.directory.path().join("blocker");
        std::fs::hard_link(&lock, &blocker).expect("blocked");
        assert_eq!(found(&fixture, &current), Some(b"token".to_vec()), "{first:?}");
        assert_eq!(fixture.file(), sealed);
        std::fs::remove_file(blocker).expect("unblocked");
        assert_eq!(found(&fixture, &current), Some(b"token".to_vec()), "{first:?}");
    }
}

#[test]
fn a_locked_keychain_does_not_block_a_sealed_former_record() {
    let (former, current) = renamed().remove(0);
    let fixture = Fixture::new();
    let program = fixture.program();
    program.write(SERVICE, "other", b"other").expect("key held");
    old_program_saves(&fixture, &former, b"token");
    fixture.keychain.set(|entries| entries.remaining = Some(0));
    assert_eq!(program.read(&current, "user").expect("sign-in"), Some(b"token".to_vec()));
}

#[test]
fn a_sign_out_after_a_move_does_not_bring_the_old_one_back() {
    for (former, current) in renamed() {
        let fixture = Fixture::new();
        old_program_saves(&fixture, &former, b"token");
        fixture.keychain.put(&former, "user", b"older");
        assert!(found(&fixture, &current).is_some());
        fixture.program().delete(&current, "user").expect("signed out");
        assert_eq!(found(&fixture, &current), None, "{current}");
        assert_eq!(fixture.keychain.get(&former, "user"), None, "{former}");
        assert_eq!(found(&fixture, &former), None, "{former}");
    }
}

#[test]
fn a_sign_out_before_any_read_removes_the_former_one() {
    for (former, current) in renamed() {
        let fixture = Fixture::new();
        old_program_saves(&fixture, &former, b"token");
        fixture.program().delete(&current, "user").expect("signed out");
        assert_eq!(found(&fixture, &current), None, "{current}");
        assert_eq!(found(&fixture, &former), None, "{former}");
    }
}

#[test]
fn an_absence_under_the_former_name_is_absent() {
    let (former, current) = renamed().remove(0);
    let fixture = Fixture::new();
    old_program_saves(&fixture, &former, b"token");
    fixture.program().delete(&former, "user").expect("signed out before the rename");
    fixture.keychain.put(&former, "user", b"stale");
    assert_eq!(found(&fixture, &current), None);
}

#[test]
fn an_old_keychain_entry_moves_and_survives_every_interruption() {
    let (former, current) = renamed().remove(0);
    for allowed in 0..=RENAMED_MOVE_OPERATIONS {
        let fixture = Fixture::new();
        fixture.keychain.put(&former, "user", b"token");
        fixture.keychain.set(|entries| entries.remaining = Some(allowed));
        let interrupted = fixture.program().read(&current, "user");
        if let Ok(found) = interrupted {
            assert_eq!(found.as_deref(), Some(b"token".as_slice()), "after {allowed}");
        }
        fixture.keychain.set(|entries| entries.remaining = None);
        assert_eq!(found(&fixture, &current), Some(b"token".to_vec()), "after {allowed}");
    }
}
