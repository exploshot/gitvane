use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::MAX_DEPENDENCY_NAME_BYTES;

pub(crate) fn check_name_length(name: &str) -> Result<()> {
    if name.len() > MAX_DEPENDENCY_NAME_BYTES {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong {
                length: name.len(),
                limit: MAX_DEPENDENCY_NAME_BYTES,
            },
        });
    }
    Ok(())
}
