use std::path::Path;

const PROBE_REPOSITORY_PATH_OPERATION: &str = "probe_repository_path";
const CANONICALIZE_REPOSITORY_PATH_OPERATION: &str = "canonicalize_repository_path";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const PICK_CLONE_DESTINATION_OPERATION: &str = "pick_clone_destination";
const PICKED_DIRECTORY_NOT_A_DIRECTORY: &str = "the selected clone parent is not a directory";
const PICKED_DIRECTORY_NOT_UTF8: &str = "the selected clone parent path is not UTF-8";

pub fn canonicalize_picked_directory(path: &Path) -> shared_errors::Result<String> {
    let canonical = path.canonicalize().map_err(|error| shared_errors::Error::Repo {
        operation: PICK_CLONE_DESTINATION_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    let metadata = canonical.metadata().map_err(|error| shared_errors::Error::Repo {
        operation: PICK_CLONE_DESTINATION_OPERATION,
        path: Some(canonical.clone()),
        detail: error.to_string(),
    })?;
    if !metadata.is_dir() {
        return Err(shared_errors::Error::Validation {
            reason: PICKED_DIRECTORY_NOT_A_DIRECTORY.to_owned(),
        });
    }
    canonical.into_os_string().into_string().map_err(|_| shared_errors::Error::Validation {
        reason: PICKED_DIRECTORY_NOT_UTF8.to_owned(),
    })
}

pub fn canonicalize_repository_path(path: &str) -> shared_errors::Result<String> {
    let canonical = Path::new(path).canonicalize().map_err(|error| shared_errors::Error::Repo {
        operation: CANONICALIZE_REPOSITORY_PATH_OPERATION,
        path: Some(path.into()),
        detail: error.to_string(),
    })?;
    canonical.into_os_string().into_string().map_err(|_| shared_errors::Error::Validation {
        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
    })
}

pub fn repository_path_exists(path: &str) -> shared_errors::Result<bool> {
    Path::new(path).try_exists().map_err(|error| shared_errors::Error::Repo {
        operation: PROBE_REPOSITORY_PATH_OPERATION,
        path: Some(path.into()),
        detail: error.to_string(),
    })
}
