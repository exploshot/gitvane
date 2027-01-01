use std::path::Path;
use text_sources::copy;

const PROBE_REPOSITORY_PATH_OPERATION: &str = "probe_repository_path";
const CANONICALIZE_REPOSITORY_PATH_OPERATION: &str = "canonicalize_repository_path";
pub fn canonicalize_repository_path(path: &str) -> shared_errors::Result<String> {
    let canonical = Path::new(path).canonicalize().map_err(|error| shared_errors::Error::Repo {
        operation: CANONICALIZE_REPOSITORY_PATH_OPERATION,
        path: Some(path.into()),
        detail: error.to_string(),
    })?;
    canonical.into_os_string().into_string().map_err(|_| shared_errors::Error::Validation {
        reason: copy::REPOSITORY_PATH_NOT_UTF8.to_owned(),
    })
}

pub fn repository_path_exists(path: &str) -> shared_errors::Result<bool> {
    Path::new(path).try_exists().map_err(|error| shared_errors::Error::Repo {
        operation: PROBE_REPOSITORY_PATH_OPERATION,
        path: Some(path.into()),
        detail: error.to_string(),
    })
}
