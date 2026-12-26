use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, Oid, Repository};
use shared_errors::Error;

use crate::clone_process::open_local_repository;
use crate::purge_repack::{is_partial_clone, shallow_boundaries};
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "partial_history";
const SHALLOW_FILE: &str = "shallow";
const OBJECTS_DIRECTORY: &str = "objects";
const PACK_DIRECTORY: &str = "pack";
const PACK_MODE: u32 = 0o444;
const MISSING_OBJECT: &str = "object not found";
const PROMISOR_REMOTES: &str = "remote\\..*\\.promisor";

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn io_failed(error: io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

pub fn history_cut(repo_path: &str) -> Result<Vec<String>, Error> {
    let cut = shallow_boundaries(&open_repository(repo_path)?)?;
    let mut cut: Vec<_> = cut.iter().map(Oid::to_string).collect();
    cut.sort_unstable();
    Ok(cut)
}

fn reaches_cut(repo: &Repository, tip: Oid) -> Result<bool, Error> {
    let cut = shallow_boundaries(repo)?;
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.push(tip).map_err(failed)?;
    for commit in walk {
        if cut.contains(&commit.map_err(failed)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn require_common_history(
    repo: &Repository,
    ours: Oid,
    theirs: Oid,
) -> Result<(), Error> {
    if !repo.is_shallow() {
        return Ok(());
    }
    match repo.merge_base(ours, theirs) {
        Ok(_) => Ok(()),
        Err(error) if error.code() == ErrorCode::NotFound => {
            if reaches_cut(repo, ours)? || reaches_cut(repo, theirs)? {
                Err(Error::HistoryNotHere)
            } else {
                Ok(())
            }
        }
        Err(error) => Err(failed(error)),
    }
}

fn lacks_contents(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    if is_partial_clone(&repo)? {
        return Ok(true);
    }
    let config = repo.config().map_err(failed)?;
    let mut promisors = config.entries(Some(PROMISOR_REMOTES)).map_err(failed)?;
    Ok(promisors.next().transpose().map_err(failed)?.is_some())
}

pub fn explain_missing_content(repo_path: &str, error: Error) -> Error {
    let is_missing = matches!(
        &error,
        Error::Git { detail, .. } | Error::Repo { detail, .. } if detail.contains(MISSING_OBJECT)
    );
    if !is_missing {
        return error;
    }
    match lacks_contents(repo_path) {
        Ok(true) => Error::ContentNotCloned,
        Ok(false) => error,
        Err(unreadable) => unreadable,
    }
}

pub(crate) fn kept_shallow_file(repo: &Repository) -> Result<Option<Vec<u8>>, Error> {
    match fs::read(shallow_path(repo)) {
        Ok(kept) => Ok(Some(kept)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_failed(error)),
    }
}

pub(crate) fn restore_shallow_file(repo: &Repository, kept: &[u8]) -> Result<(), Error> {
    fs::write(shallow_path(repo), kept).map_err(io_failed)
}

fn shallow_path(repo: &Repository) -> PathBuf {
    repo.commondir().join(SHALLOW_FILE)
}

pub(crate) fn complete_from_local(
    repo: &Repository,
    source: &Path,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let source = open_local_repository(source)?;
    let source_cut = shallow_boundaries(&source)?;
    let mut still_cut = BTreeSet::new();
    let mut walk = source.revwalk().map_err(failed)?;
    for oid in shallow_boundaries(repo)? {
        match source.find_commit(oid) {
            Ok(_) => walk.push(oid).map_err(failed)?,
            Err(error) if error.code() == ErrorCode::NotFound => {
                still_cut.insert(oid);
            }
            Err(error) => return Err(failed(error)),
        }
    }
    let mut pack = source.packbuilder().map_err(failed)?;
    for oid in walk {
        checkpoint()?;
        let oid = oid.map_err(failed)?;
        pack.insert_commit(oid).map_err(failed)?;
        if source_cut.contains(&oid) {
            still_cut.insert(oid);
        }
    }
    if pack.object_count() > 0 {
        let packs = repo.commondir().join(OBJECTS_DIRECTORY).join(PACK_DIRECTORY);
        fs::create_dir_all(&packs).map_err(io_failed)?;
        pack.write(&packs, PACK_MODE).map_err(failed)?;
    }
    if still_cut.is_empty() {
        return fs::remove_file(shallow_path(repo)).map_err(io_failed);
    }
    let lines: String = still_cut.iter().map(|oid| format!("{oid}\n")).collect();
    restore_shallow_file(repo, lines.as_bytes())
}
