use std::io::{self, ErrorKind};
use std::thread;
use std::time::Duration;

// see NGG-890/NGG-861/NGG-455
pub(crate) const SPAWN_ATTEMPTS: usize = 4;
const SPAWN_RETRY_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) fn spawn_with_retry<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 1..SPAWN_ATTEMPTS {
        match spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy => {
                thread::sleep(SPAWN_RETRY_INTERVAL);
            }
            Err(error) => return Err(error),
        }
    }
    spawn()
}
