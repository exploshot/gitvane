use std::path::PathBuf;

pub fn resolve_remote_resource_dir<E>(
    resolve: impl FnOnce() -> Result<PathBuf, E>,
    diagnose: impl FnOnce(E),
) -> Option<PathBuf> {
    match resolve() {
        Ok(path) => Some(path),
        Err(error) => {
            diagnose(error);
            None
        }
    }
}
