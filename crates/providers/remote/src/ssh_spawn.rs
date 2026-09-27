use std::io::{self, ErrorKind};
use std::thread;
use std::time::Duration;

// see NGG-890/NGG-861/NGG-455
pub(crate) const SPAWN_ATTEMPTS: usize = 4;
const SPAWN_RETRY_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) fn spawn_with_retry<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut retries_left = SPAWN_ATTEMPTS - 1;
    loop {
        match spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && retries_left > 0 => {
                retries_left -= 1;
                thread::sleep(SPAWN_RETRY_INTERVAL);
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) async fn spawn_with_retry_async<T>(
    mut spawn: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut retries_left = SPAWN_ATTEMPTS - 1;
    loop {
        match spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && retries_left > 0 => {
                retries_left -= 1;
                tokio::time::sleep(SPAWN_RETRY_INTERVAL).await;
            }
            Err(error) => return Err(error),
        }
    }
}
