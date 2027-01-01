use std::path::{Component, Path, PathBuf};

use git2::{Config, ErrorCode, Repository, Submodule};
use shared_errors::Error;
use shared_types::remote_clone::CloneUrl;
use shared_types::submodule_address::NO_REMOTE_FOR_RELATIVE_ADDRESS;
use shared_types::{address_without_secrets, is_relative_address, resolve_recorded};

use super::{
    ORIGIN_URL_CONFIG_KEY, STORE_CONFIG_FILE, SUBMODULE_GITDIR_UNOWNED_REASON,
    SUBMODULE_MODULES_DIR, SUBMODULE_SYNC_OPERATION, SUBMODULE_URL_MISSING_REASON,
    canonical_workdir, child_remote_name, configured_name, has_git_entry,
    require_owned_child_gitdir, require_parent_source_url, resolved_submodule_url,
};
use crate::pull_request_branch::PULL_REQUEST_REMOTE_KEY;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::remote_address::scp_hides_password;
use crate::remotes::{fetch_url, filesystem_location, filesystem_remote_path, remote_base};
use crate::repository::{git_err, open_repository, repository_directory_error};

const RESOLVE_OPERATION: &str = "submodule_address";
const DEFAULT_REMOTE: &str = "origin";
const ADDRESS_CHANGED: &str =
    "the address differs from the one shown; the remote may have changed, so look again";
const CONFIG_FILE: &str = "config";
const POSSIBLE_REMOTES: &str = "possible remotes";
const UNUSABLE_REMOTE: [ErrorCode; 3] =
    [ErrorCode::NotFound, ErrorCode::InvalidSpec, ErrorCode::Ambiguous];
const MISSING_FOLDER: [std::io::ErrorKind; 3] = [
    std::io::ErrorKind::NotFound,
    std::io::ErrorKind::NotADirectory,
    std::io::ErrorKind::PermissionDenied,
];

enum BaseRemote {
    Chosen(String),
    Unchosen(Vec<String>),
}

fn upstream_remote(repository: &Repository) -> Result<Option<String>, Error> {
    let failed = |error| git_err(RESOLVE_OPERATION, error);
    let branch = match repository.head() {
        _ if crate::own_head::is_borrowed(repository) => crate::own_head::own_branch(repository)?,
        Ok(head) if head.is_branch() => head.shorthand().ok().map(str::to_owned),
        Ok(_) | Err(_) => None,
    };
    let Some(branch) = branch else {
        return Ok(None);
    };
    match repository.branch_upstream_remote(&format!("{LOCAL_BRANCH_REF_PREFIX}{branch}")) {
        Ok(remote) => match remote.as_str() {
            Ok(name) => Ok(Some(name.to_owned())),
            Err(_) => Ok(None),
        },
        Err(error) if UNUSABLE_REMOTE.contains(&error.code()) => Ok(None),
        Err(error) => Err(failed(error)),
    }
}

fn base_remote(repository: &Repository) -> Result<BaseRemote, Error> {
    let failed = |error| git_err(RESOLVE_OPERATION, error);
    let listed = repository.remotes().map_err(failed)?;
    let Ok(mut names) = listed.iter().collect::<Result<Vec<&str>, _>>() else {
        return Ok(BaseRemote::Unchosen(Vec::new()));
    };
    let config = repository.config().map_err(failed)?;
    names.retain(|name| {
        let marker = format!("remote.{name}.{PULL_REQUEST_REMOTE_KEY}");
        !matches!(config.get_bool(&marker), Ok(true))
    });
    let chosen = upstream_remote(repository)?
        .filter(|upstream| names.contains(&upstream.as_str()))
        .or_else(|| names.contains(&DEFAULT_REMOTE).then(|| DEFAULT_REMOTE.to_owned()))
        .or_else(|| match names.as_slice() {
            [only] => Some((*only).to_owned()),
            _ => None,
        });
    Ok(match chosen {
        Some(name) => BaseRemote::Chosen(name),
        None => BaseRemote::Unchosen(names.into_iter().map(str::to_owned).collect()),
    })
}

fn remote_address(repository: &Repository, name: &str) -> Result<Option<String>, Error> {
    let remote = match repository.find_remote(name) {
        Ok(remote) => remote,
        Err(error) if UNUSABLE_REMOTE.contains(&error.code()) => return Ok(None),
        Err(error) => return Err(git_err(RESOLVE_OPERATION, error)),
    };
    let Ok(url) = fetch_url(&remote) else {
        return Ok(None);
    };
    if scp_hides_password(url) {
        return Ok(None);
    }
    Ok(match filesystem_location(url, Some(remote_base(repository))) {
        Some(path) => folder_address(&path),
        None => Some(address_without_secrets(url)),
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

fn folder_address(path: &Path) -> Option<String> {
    let real = match path.canonicalize() {
        Ok(real) => real,
        Err(error) if MISSING_FOLDER.contains(&error.kind()) => lexical(path),
        Err(_) => return None,
    };
    real.to_str().map(str::to_owned)
}

pub(super) fn address_base(repository: &Repository) -> Result<Option<String>, Error> {
    match base_remote(repository)? {
        BaseRemote::Chosen(name) => remote_address(repository, &name),
        BaseRemote::Unchosen(_) => Ok(None),
    }
}

fn required_base(repository: &Repository) -> Result<Option<String>, Error> {
    match base_remote(repository)? {
        BaseRemote::Chosen(name) => remote_address(repository, &name),
        BaseRemote::Unchosen(names) if names.is_empty() => Ok(None),
        BaseRemote::Unchosen(names) => Err(Error::Validation {
            reason: format!(
                "{NO_REMOTE_FOR_RELATIVE_ADDRESS}; {POSSIBLE_REMOTES}: {}",
                names.join(", ")
            ),
        }),
    }
}

pub(super) fn recorded_address(repository: &Repository, written: &str) -> Result<String, Error> {
    let base = if is_relative_address(written) { required_base(repository)? } else { None };
    resolve_recorded(base.as_deref(), written)
}

pub(super) fn typed_address(repository: &Repository, written: &str) -> Result<CloneUrl, Error> {
    CloneUrl::try_from(recorded_address(repository, written)?)
}

pub fn submodule_address(repo_path: &str, written: &str) -> Result<CloneUrl, Error> {
    typed_address(&open_repository(repo_path)?, written)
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

pub(super) fn pinned(pin: Option<&str>, resolved: String) -> Result<String, Error> {
    let Some(pin) = pin else {
        return Ok(resolved);
    };
    if pin == resolved {
        return Ok(resolved);
    }
    if let Some(shown) = canonical_folder(pin)?
        && canonical_folder(&resolved)? == Some(shown)
    {
        return Ok(pin.to_owned());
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
    let resolved = pinned(pin, resolved_submodule_url(repository, submodule)?)?;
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
