use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use shared_errors::Error;

#[cfg(target_os = "macos")]
const DESCRIPTOR_CEILING: u64 = 10240;
#[cfg(not(target_os = "macos"))]
const DESCRIPTOR_CEILING: u64 = 1_048_576;
const DESCRIPTOR_STATE: &str = "raised file descriptor limit";
const DESCRIPTOR_OWNER: &str = "RLIMIT_NOFILE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorLimitRaise {
    pub previous: u64,
    pub raised: u64,
}

pub fn raise_descriptor_limit() -> Result<DescriptorLimitRaise, Error> {
    let limits = getrlimit(Resource::Nofile);
    let target =
        limits.maximum.map_or(DESCRIPTOR_CEILING, |maximum| maximum.min(DESCRIPTOR_CEILING));
    let previous = match limits.current {
        Some(current) if current < target => current,
        Some(current) => return Ok(DescriptorLimitRaise { previous: current, raised: current }),
        None => return Ok(DescriptorLimitRaise { previous: target, raised: target }),
    };
    setrlimit(Resource::Nofile, Rlimit { current: Some(target), maximum: limits.maximum })
        .map_err(|_| Error::ProcessStateUnavailable {
            state: DESCRIPTOR_STATE,
            owner: DESCRIPTOR_OWNER,
        })?;
    Ok(DescriptorLimitRaise { previous, raised: target })
}
