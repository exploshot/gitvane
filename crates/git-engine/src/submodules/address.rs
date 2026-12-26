use std::path::{Component, Path, PathBuf};

use git2::{Config, ErrorCode, Repository, Submodule};
use shared_errors::Error;
use shared_types::remote_clone::CloneUrl;
use shared_types::{address_without_secrets, is_relative_address, resolve_address};

use super::{
    ORIGIN_URL_CONFIG_KEY, STORE_CONFIG_FILE, SUBMODULE_GITDIR_UNOWNED_REASON,
    SUBMODULE_MODULES_DIR, SUBMODULE_SYNC_OPERATION, SUBMODULE_URL_MISSING_REASON,
    canonical_workdir, child_remote_name, configured_name, has_git_entry,
    require_owned_child_gitdir, require_parent_source_url, resolved_submodule_url,
};
use crate::remotes::{fetch_url, filesystem_remote_path, remote_base};
use crate::repository::{git_err, open_repository, repository_directory_error};

const RESOLVE_OPERATION: &str = "submodule_address";
const DEFAULT_REMOTE: &str = "origin";
const ADDRESS_CHANGED: &str =
    "the address differs from the one shown; the remote may have changed, so look again";
const CONFIG_FILE: &str = "config";

fn upstream_remote(repository: &Repository) -> Result<Option<String>, Error> {
    let failed = |error| git_err(RESOLVE_OPERATION, error);
    let head = match repository.head() {
        Ok(head) if head.is_branch() => head,
        Ok(_) => return Ok(None),
        Err(error) if error.code() == ErrorCode::UnbornBranch => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    match repository.branch_upstream_remote(head.name().map_err(failed)?) {
        Ok(remote) => {
            let name = remote.as_str().map_err(failed)?;
            Ok((name != ".").then(|| name.to_owned()))
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(failed(error)),
    }
}

fn base_remote(repository: &Repository) -> Result<Option<String>, Error> {
    if let Some(name) = upstream_remote(repository)? {
        return Ok(Some(name));
    }
    let failed = |error| git_err(RESOLVE_OPERATION, error);
    let names = repository.remotes().map_err(failed)?;
    let mut all = Vec::with_capacity(names.len());
    for name in names.iter() {
        all.push(name.map_err(failed)?.to_owned());
    }
    if all.iter().any(|name| name == DEFAULT_REMOTE) {
        return Ok(Some(DEFAULT_REMOTE.to_owned()));
    }
    Ok(match all.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    })
}

fn lexical(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

fn folder_address(path: &Path) -> Result<String, Error> {
    let real = match path.canonicalize() {
        Ok(real) => real,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            lexical(path)
        }
        Err(error) => return Err(repository_directory_error(path, error)),
    };
    real.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: real.clone() })
}

pub(super) fn address_base(repository: &Repository) -> Result<Option<String>, Error> {
    let Some(name) = base_remote(repository)? else {
        return Ok(None);
    };
    let remote = match repository.find_remote(&name) {
        Ok(remote) => remote,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(RESOLVE_OPERATION, error)),
    };
    let url = fetch_url(&remote)?;
    match filesystem_remote_path(url, Some(remote_base(repository)))? {
        Some(path) => folder_address(&path).map(Some),
        None => Ok(Some(address_without_secrets(url))),
    }
}

pub(super) fn resolved_address(repository: &Repository, written: &str) -> Result<CloneUrl, Error> {
    let base = if is_relative_address(written) { address_base(repository)? } else { None };
    resolve_address(base.as_deref(), written)
}

pub fn submodule_address(repo_path: &str, written: &str) -> Result<CloneUrl, Error> {
    resolved_address(&open_repository(repo_path)?, written)
}

pub fn submodule_fetch_source(repo_path: &str, path: &str) -> Result<String, Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let name = configured_name(&repository, &workdir, path, SUBMODULE_SYNC_OPERATION)?;
    let submodule =
        repository.find_submodule(&name).map_err(|error| git_err(RESOLVE_OPERATION, error))?;
    resolved_submodule_url(&repository, &submodule)
}

fn canonical_folder(address: &str) -> Result<Option<PathBuf>, Error> {
    let Some(path) = filesystem_remote_path(address, None)? else {
        return Ok(None);
    };
    path.canonicalize().map(Some).map_err(|error| repository_directory_error(&path, error))
}

pub(super) fn pinned(pin: Option<&str>, resolved: CloneUrl) -> Result<CloneUrl, Error> {
    let Some(pin) = pin else {
        return Ok(resolved);
    };
    if pin == resolved.as_str() {
        return Ok(resolved);
    }
    if let Some(shown) = canonical_folder(pin)?
        && canonical_folder(resolved.as_str())? == Some(shown)
    {
        return CloneUrl::try_from(pin.to_owned());
    }
    Err(Error::Validation { reason: ADDRESS_CHANGED.to_owned() })
}

pub(super) fn record_missing_url(
    repository: &Repository,
    submodule: &Submodule<'_>,
    name: &str,
) -> Result<(), Error> {
    let file = repository.commondir().join(CONFIG_FILE);
    let (file, key, earlier) = setting(file, format!("submodule.{name}.url"))?;
    if earlier.is_some() {
        return Ok(());
    }
    let resolved = resolved_submodule_url(repository, submodule)?;
    require_parent_source_url(repository, &resolved)?;
    put(&file, &key, Some(&resolved))
}

type Setting = (PathBuf, String, Option<String>);

fn setting(file: PathBuf, key: String) -> Result<Setting, Error> {
    let failed = |error| git_err(SUBMODULE_SYNC_OPERATION, error);
    let value = match Config::open(&file).and_then(|config| config.get_string(&key)) {
        Ok(value) => Some(value),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(failed(error)),
    };
    Ok((file, key, value))
}

fn put(file: &Path, key: &str, value: Option<&str>) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_SYNC_OPERATION, error);
    let mut config = Config::open(file).map_err(failed)?;
    let written = match value {
        Some(value) => config.set_str(key, value),
        None => match config.remove(key) {
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            outcome => outcome,
        },
    };
    written.map_err(failed)
}

fn child_setting(
    repository: &Repository,
    submodule: &Submodule<'_>,
    store: Option<&Path>,
) -> Result<Option<Setting>, Error> {
    if let Some(store) = store {
        let config = store.join(STORE_CONFIG_FILE);
        let modules = repository.path().join(SUBMODULE_MODULES_DIR);
        let real = |path: &Path| {
            path.canonicalize().map_err(|error| repository_directory_error(path, error))
        };
        if !real(&config)?.starts_with(real(&modules)?) {
            return Err(Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() });
        }
        return setting(config, ORIGIN_URL_CONFIG_KEY.to_owned()).map(Some);
    }
    let child = match submodule.open() {
        Ok(child) => child,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(SUBMODULE_SYNC_OPERATION, error)),
    };
    let key = format!("remote.{}.url", child_remote_name(&child)?);
    setting(child.path().join(CONFIG_FILE), key).map(Some)
}

pub(super) fn publish_url(
    repository: &Repository,
    submodule: &mut Submodule<'_>,
    name: &str,
    path: &str,
    store: Option<&Path>,
    pin: Option<&str>,
) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_SYNC_OPERATION, error);
    let written = submodule
        .url()
        .map_err(failed)?
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_URL_MISSING_REASON.to_owned() })?
        .to_owned();
    let resolved = resolved_submodule_url(repository, submodule)?;
    let resolved = match pin {
        Some(pin) => pinned(Some(pin), CloneUrl::try_from(resolved)?)?.as_str().to_owned(),
        None => resolved,
    };
    let workdir = canonical_workdir(repository)?;
    let relative = is_relative_address(&written);
    if relative {
        require_parent_source_url(repository, &resolved)?;
        if has_git_entry(&workdir.join(path))? {
            require_owned_child_gitdir(repository, &workdir, path)?;
        }
    }
    let parent = repository.commondir().join(CONFIG_FILE);
    let url_key = format!("submodule.{name}.url");
    let mut earlier = vec![
        setting(parent.clone(), url_key.clone())?,
        setting(parent.clone(), format!("submodule.{name}.update"))?,
    ];
    let child = child_setting(repository, submodule, store)?;
    let child_target = child.as_ref().map(|(file, key, _)| (file.clone(), key.clone()));
    earlier.extend(child);
    let applied =
        apply_url(submodule, (&parent, &url_key), child_target, &resolved, relative, store);
    let Err(failure) = applied else {
        return Ok(());
    };
    let left: Vec<String> = earlier
        .iter()
        .filter_map(|(file, key, value)| put(file, key, value.as_deref()).err())
        .map(|error| error.to_string())
        .collect();
    if left.is_empty() {
        return Err(failure);
    }
    Err(Error::Validation { reason: format!("{failure}; {}", left.join("; ")) })
}

fn apply_url(
    submodule: &mut Submodule<'_>,
    (parent, url_key): (&Path, &str),
    child: Option<(PathBuf, String)>,
    resolved: &str,
    relative: bool,
    store: Option<&Path>,
) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_SYNC_OPERATION, error);
    if relative {
        put(parent, url_key, Some(resolved))?;
    } else {
        submodule.init(false).map_err(failed)?;
        submodule.sync().map_err(failed)?;
    }
    match child {
        Some((file, key)) if relative || store.is_some() => put(&file, &key, Some(resolved)),
        _ => Ok(()),
    }
}
