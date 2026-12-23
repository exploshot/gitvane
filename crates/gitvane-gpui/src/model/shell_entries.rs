use std::path::Path;

use crate::copy;
use crate::remote::RemoteRuntime;
use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;

pub struct RepositoryDisplay {
    pub name: String,
    pub location: Option<String>,
}

pub fn repository_display(
    path: &Path,
    remote: Option<&RemoteRuntime>,
) -> Result<RepositoryDisplay> {
    if let Some(text) = path.to_str().filter(|text| is_remote_endpoint(text)) {
        return remote_display(text, remote);
    }
    let name = path
        .file_name()
        .ok_or_else(|| Error::Validation { reason: copy::REPOSITORY_PATH_UNNAMED.to_owned() })?;
    Ok(RepositoryDisplay { name: name.to_string_lossy().into_owned(), location: None })
}

fn remote_display(endpoint: &str, remote: Option<&RemoteRuntime>) -> Result<RepositoryDisplay> {
    let display = remote.ok_or(Error::RemoteSessionUnavailable)?.repository_display(endpoint)?;
    Ok(RepositoryDisplay { name: display.name, location: Some(display.location) })
}
