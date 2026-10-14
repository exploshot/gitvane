use shared_errors::{AgentToolingRejection, Error, Result};

pub(crate) fn elapsed_milliseconds(milliseconds: u128) -> Result<u64> {
    u64::try_from(milliseconds).map_err(|_| Error::AgentTooling {
        reason: AgentToolingRejection::LimitExceeded,
    })
}
