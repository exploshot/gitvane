#![cfg(unix)]

use std::sync::mpsc;
use std::time::Duration;

use shared_errors::Error;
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

#[test]
fn contended_migration_lock_returns_busy_and_allows_retry() {
    let directory = tempfile::tempdir().expect("database directory");
    let path = sql_database_path(directory.path());
    let held_path = path.clone();
    let (entered_sender, entered_receiver) = mpsc::channel();
    let (release_sender, release_receiver) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        with_migration_lock_for_test(&held_path, || {
            entered_sender.send(()).expect("lock acquired");
            release_receiver.recv().expect("lock released");
            Ok(())
        })
    });
    entered_receiver.recv_timeout(LOCK_WAIT).expect("lock acquired");

    let contended_path = path.clone();
    let (result_sender, result_receiver) = mpsc::channel();
    let contender = std::thread::spawn(move || {
        result_sender
            .send(with_migration_lock_for_test(&contended_path, || Ok(())))
            .expect("lock result sent");
    });
    let contended = result_receiver.recv_timeout(LOCK_WAIT);
    release_sender.send(()).expect("release lock");
    holder.join().expect("holder thread").expect("holder result");
    contender.join().expect("contender thread");
    assert!(matches!(
        contended.expect("contended lock returned promptly"),
        Err(Error::StoreBusy { operation: "sql_migration_lock", .. })
    ));
    with_migration_lock_for_test(&path, || Ok(())).expect("lock retry succeeds");
}
