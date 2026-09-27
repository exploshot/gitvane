#![cfg(unix)]

use std::io::{self, ErrorKind};

#[path = "../src/ssh_spawn.rs"]
mod ssh_spawn;

const EXPECTED_SPAWN_ATTEMPTS: usize = 4;

#[tokio::test]
async fn executable_file_busy_is_retried_until_spawn_succeeds() {
    let mut attempts = 0;
    let child = ssh_spawn::spawn_with_retry_async(|| {
        attempts += 1;
        if attempts < ssh_spawn::SPAWN_ATTEMPTS {
            Err(io::Error::from(ErrorKind::ExecutableFileBusy))
        } else {
            Ok(attempts)
        }
    })
    .await
    .unwrap();

    assert_eq!(child, ssh_spawn::SPAWN_ATTEMPTS);
    assert_eq!(attempts, ssh_spawn::SPAWN_ATTEMPTS);
}

#[test]
fn executable_file_busy_stops_after_the_bounded_attempts() {
    assert_eq!(ssh_spawn::SPAWN_ATTEMPTS, EXPECTED_SPAWN_ATTEMPTS);
    let mut attempts = 0;
    let error = ssh_spawn::spawn_with_retry(|| -> io::Result<()> {
        attempts += 1;
        Err(io::Error::from(ErrorKind::ExecutableFileBusy))
    })
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::ExecutableFileBusy);
    assert_eq!(attempts, EXPECTED_SPAWN_ATTEMPTS);
}

#[test]
fn other_spawn_errors_are_not_retried() {
    let mut attempts = 0;
    let error = ssh_spawn::spawn_with_retry(|| -> io::Result<()> {
        attempts += 1;
        Err(io::Error::from(ErrorKind::NotFound))
    })
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(attempts, 1);
}
