use std::path::PathBuf;

const REMOTE_BUNDLED_RESOURCES_UNAVAILABLE: &str = "remote bundled resources unavailable";

pub fn resolve_remote_resource_dir<E: std::fmt::Display>(
    resolve: impl FnOnce() -> Result<PathBuf, E>,
) -> Option<PathBuf> {
    resolve().inspect_err(|error| eprintln!("{REMOTE_BUNDLED_RESOURCES_UNAVAILABLE}: {error}")).ok()
}
