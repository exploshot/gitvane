use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_PATH_BYTES};

pub(crate) fn validate_dependency_path(path: &str, allow_empty: bool) -> bool {
    (allow_empty && path.is_empty())
        || (path.len() <= MAX_DEPENDENCY_PATH_BYTES
            && !path.contains(['\\', ':'])
            && !path.chars().any(char::is_control)
            && !path.split('/').any(|part| part.is_empty() || part == "." || part == ".."))
}

pub(crate) fn check_name_length(name: &str) -> Result<()> {
    check_name_byte_length(name.len())
}

pub(crate) fn check_name_length_with_suffix(name: &str, suffix: &str) -> Result<()> {
    check_name_byte_length(name.len().saturating_add(suffix.len()))
}

fn check_name_byte_length(length: usize) -> Result<()> {
    if length > MAX_DEPENDENCY_NAME_BYTES {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong {
                length,
                limit: MAX_DEPENDENCY_NAME_BYTES,
            },
        });
    }
    Ok(())
}
