use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::repository_open_preview::RepositoryOpenPreview;
use shared_types::{BranchRef, RemoteEntry, RepositoryStatus};

use crate::reads::ReadServices;

const CACHE_UNAVAILABLE_DETAIL: &str = "repository open preview cache store is unavailable";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";

pub fn repository_open_preview_key(path: &Path) -> Result<String> {
    let canonical = path
        .canonicalize()
        .map_err(|_| Error::RepositoryPathUnavailable { path: path.to_path_buf() })?;
    canonical
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })
}

pub fn read_repository_open_preview(
    services: &ReadServices,
    path: &Path,
) -> Result<Option<RepositoryOpenPreview>> {
    let database = cache_database(services)?;
    let key = repository_open_preview_key(path)?;
    let preview = store::get_repository_open_preview(database, key.as_bytes())?;
    Ok(preview.filter(|preview| preview.belongs_to(&key)))
}

pub fn update_repository_refs_preview(
    services: &ReadServices,
    path: &Path,
    branches: Vec<BranchRef>,
    remotes: Vec<RemoteEntry>,
    tags: Option<Vec<String>>,
) -> Result<()> {
    update_repository_preview(services, path, move |preview| {
        preview.branches = branches;
        preview.remotes = remotes;
        if let Some(tags) = tags {
            preview.tags = tags;
        }
    })
}

pub fn update_repository_status_preview(
    services: &ReadServices,
    path: &Path,
    status: RepositoryStatus,
) -> Result<()> {
    update_repository_preview(services, path, move |preview| {
        preview.status = Some(status);
    })
}

fn update_repository_preview(
    services: &ReadServices,
    path: &Path,
    change: impl FnOnce(&mut RepositoryOpenPreview),
) -> Result<()> {
    let database = cache_database(services)?;
    let key = repository_open_preview_key(path)?;
    let stored = store::get_repository_open_preview(database, key.as_bytes())?
        .filter(|preview| preview.belongs_to(&key));
    let mut preview = match stored {
        Some(preview) => preview,
        None => RepositoryOpenPreview::empty(key.clone()),
    };
    change(&mut preview);
    store::put_repository_open_preview(database, &key, key.as_bytes(), &preview)
}

fn cache_database(services: &ReadServices) -> Result<&store::StoreHandle> {
    services
        .graph_cache
        .as_ref()
        .map(|service| service.database())
        .ok_or_else(|| Error::Ipc { detail: CACHE_UNAVAILABLE_DETAIL.to_string() })
}
