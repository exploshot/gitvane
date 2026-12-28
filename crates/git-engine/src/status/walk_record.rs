use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard};

use git2::{Config, ErrorCode, Repository};
use shared_errors::Error;
use shared_types::StatusEntry;

use super::ignore_rules::{ATTRIBUTES, EXCLUDES, configured_file};
use super::index_file::Stat;
use super::{STATUS_CONFIG_OPERATION, STATUS_FILE_OPERATION};
use crate::repository::git_err;
use crate::validation::is_absent;

const SYSTEM_ATTRIBUTES: &str = "gitattributes";
const INFO_FILES: [&str; 2] = ["info/exclude", "info/attributes"];
const WALKS_POISONED: &str = "the record of walked repositories is unavailable";

pub(super) type OutsideFiles = Vec<(PathBuf, Option<Stat>)>;

struct Walked {
    outside: OutsideFiles,
    entries: Vec<StatusEntry>,
}

static WALKS: LazyLock<Mutex<HashMap<PathBuf, Walked>>> = LazyLock::new(Mutex::default);

fn walks() -> Result<MutexGuard<'static, HashMap<PathBuf, Walked>>, Error> {
    WALKS.lock().map_err(|_| Error::Git {
        operation: STATUS_FILE_OPERATION,
        detail: WALKS_POISONED.to_owned(),
    })
}

pub(super) fn outside_files(repo: &Repository) -> Result<Option<OutsideFiles>, Error> {
    let config = repo.config().map_err(|error| git_err(STATUS_CONFIG_OPERATION, error))?;
    let mut paths: Vec<_> = INFO_FILES.map(|file| repo.commondir().join(file)).into();
    for file in [EXCLUDES, ATTRIBUTES] {
        paths.extend(configured_file(&config, file)?);
    }
    let finders = [Config::find_global, Config::find_xdg, Config::find_system];
    for (number, find) in finders.into_iter().enumerate() {
        match find() {
            Ok(path) => {
                if number + 1 == finders.len() {
                    paths.push(path.with_file_name(SYSTEM_ATTRIBUTES));
                }
                paths.push(path);
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(_) => return Ok(None),
        }
    }
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        match std::fs::metadata(&path) {
            Ok(metadata) => files.push((path, Some(Stat::of(&metadata)))),
            Err(error) if is_absent(&error) => files.push((path, None)),
            Err(_) => return Ok(None),
        }
    }
    Ok(Some(files))
}

pub(super) fn remember(
    repo: &Repository,
    outside: Option<OutsideFiles>,
    entries: &[StatusEntry],
) -> Result<(), Error> {
    let key = repo.path().to_path_buf();
    match outside {
        Some(outside) => {
            walks()?.insert(key, Walked { outside, entries: entries.to_vec() });
        }
        None => {
            walks()?.remove(&key);
        }
    }
    Ok(())
}

pub(super) fn still_holds(
    repo: &Repository,
    outside: &OutsideFiles,
    entries: &[StatusEntry],
) -> Result<bool, Error> {
    Ok(walks()?
        .get(repo.path())
        .is_some_and(|walked| walked.outside == *outside && walked.entries == entries))
}
