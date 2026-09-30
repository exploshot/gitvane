use std::path::Path;

const PROBE_REPOSITORY_PATH_OPERATION: &str = "probe_repository_path";

pub fn repository_path_exists(path: &str) -> shared_errors::Result<bool> {
    Path::new(path).try_exists().map_err(|error| shared_errors::Error::Repo {
        operation: PROBE_REPOSITORY_PATH_OPERATION,
        path: Some(path.into()),
        detail: error.to_string(),
    })
}
