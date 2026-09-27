use std::io;
use std::time::Duration;

use tokio::process::{Child, Command};

const SPAWN_ATTEMPTS: usize = 4;
const SPAWN_RETRY_DELAY: Duration = Duration::from_millis(10);

pub(super) async fn spawn(command: &mut Command) -> io::Result<Child> {
    for _ in 1..SPAWN_ATTEMPTS {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                tokio::time::sleep(SPAWN_RETRY_DELAY).await;
            }
            Err(error) => return Err(error),
        }
    }
    command.spawn()
}

pub(super) fn spawn_blocking(command: &mut Command) -> io::Result<Child> {
    for _ in 1..SPAWN_ATTEMPTS {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(SPAWN_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
    command.spawn()
}
