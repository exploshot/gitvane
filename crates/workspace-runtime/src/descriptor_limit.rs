use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use shared_errors::Error;

#[cfg(target_os = "macos")]
const DESCRIPTOR_CEILING: u64 = 10240;
#[cfg(not(target_os = "macos"))]
const DESCRIPTOR_CEILING: u64 = 1_048_576;
const DESCRIPTOR_STATE: &str = "raised file descriptor limit";
const DESCRIPTOR_OWNER: &str = "RLIMIT_NOFILE";

pub fn raise_descriptor_limit() -> Result<u64, Error> {
    let limits = getrlimit(Resource::Nofile);
    let target =
        limits.maximum.map_or(DESCRIPTOR_CEILING, |maximum| maximum.min(DESCRIPTOR_CEILING));
    match limits.current {
        Some(current) if current < target => {}
        Some(current) => return Ok(current),
        None => return Ok(target),
    }
    setrlimit(Resource::Nofile, Rlimit { current: Some(target), maximum: limits.maximum })
        .map_err(|_| Error::ProcessStateUnavailable {
            state: DESCRIPTOR_STATE,
            owner: DESCRIPTOR_OWNER,
        })?;
    Ok(target)
}
