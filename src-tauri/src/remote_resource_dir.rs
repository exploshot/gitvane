use std::path::PathBuf;

pub fn resolve_remote_resource_dir<E>(
    resolve: impl FnOnce() -> Result<PathBuf, E>,
) -> Option<PathBuf> {
    resolve().ok()
}
