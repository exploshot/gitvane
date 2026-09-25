use shared_errors::{LeaseError, LeaseResult};
use std::path::{Component, Path};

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
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(LeaseError::InvalidInput);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/private/lease_validation.rs"]
mod tests;
