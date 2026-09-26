use shared_errors::{LeaseError, LeaseResult};
use std::path::Path;

const MAX_LABEL_BYTES: usize = 256;

pub(crate) fn validate_label(value: &str) -> LeaseResult<()> {
    if value.trim().is_empty()
        || value.len() > MAX_LABEL_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(LeaseError::InvalidInput);
    }
    Ok(())
}

pub(crate) fn validate_absolute_path(path: &Path) -> LeaseResult<()> {
    if !path.is_absolute()
        || path
            .to_string_lossy()
            .split(std::path::is_separator)
            .any(|component| matches!(component, "." | ".."))
    {
        return Err(LeaseError::InvalidInput);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/private/lease_validation.rs"]
mod tests;
