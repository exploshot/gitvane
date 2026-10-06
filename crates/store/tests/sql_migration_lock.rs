#![cfg(unix)]

use std::sync::mpsc;
use std::time::Duration;

use store::{sql_database_path, with_migration_lock_for_test};

const LOCK_WAIT: Duration = Duration::from_secs(10);

#[test]
fn unrelated_database_migration_locks_do_not_block_each_other() {
    let first_directory = tempfile::tempdir().expect("first directory");
    let second_directory = tempfile::tempdir().expect("second directory");
    let first_path = sql_database_path(first_directory.path());
    let second_path = sql_database_path(second_directory.path());
    let (entered_sender, entered_receiver) = mpsc::channel();
    let (release_sender, release_receiver) = mpsc::channel();
    let first = std::thread::spawn(move || {
        with_migration_lock_for_test(&first_path, || {
            entered_sender.send(()).expect("first lock acquired");
            release_receiver.recv().expect("first lock released");
            Ok(())
        })
    });
    entered_receiver.recv_timeout(LOCK_WAIT).expect("first lock acquired");

    let (second_sender, second_receiver) = mpsc::channel();
    let second = std::thread::spawn(move || {
        second_sender
            .send(with_migration_lock_for_test(&second_path, || Ok(())))
            .expect("second lock result sent");
    });
    let independent = second_receiver.recv_timeout(LOCK_WAIT);
    release_sender.send(()).expect("release first lock");
    first.join().expect("first lock thread").expect("first lock result");
    second.join().expect("second lock thread");
    independent.expect("second database waited for first lock").expect("second lock result");
}
