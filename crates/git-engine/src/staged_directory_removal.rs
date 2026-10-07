use std::io;
use std::path::Path;
use std::thread;
use std::time::Duration;

const MAX_STAGED_DELETE_ATTEMPTS: usize = 64;
const STAGED_DELETE_RETRY_DELAY: Duration = Duration::from_millis(5);

pub fn remove_staged_directory_with(
    path: &Path,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut attempts_remaining = MAX_STAGED_DELETE_ATTEMPTS;
    loop {
        attempts_remaining -= 1;
        match remove(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error)
                if error.kind() == io::ErrorKind::DirectoryNotEmpty && attempts_remaining > 0 =>
            {
                thread::sleep(STAGED_DELETE_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}
