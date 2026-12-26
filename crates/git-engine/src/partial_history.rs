use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::{self, Write};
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
const LOCK_EXTENSION: &str = "lock";
const TAG_REFS: &str = "refs/tags/*";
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

fn missing_id(detail: &str) -> Option<&str> {
    let (_, named) = detail.split_once(MISSING_OBJECT)?;
    Some(named.split_once('(')?.1.split_once(')')?.0)
}

pub fn explain_missing_content(repo_path: &str, asked: &str, error: Error) -> Error {
    let is_content = match &error {
        Error::Git { detail, .. } | Error::Repo { detail, .. } => {
            missing_id(detail).is_some_and(|id| !asked.contains(id))
        }
        _ => false,
    };
    if !is_content {
        return error;
    }
    match lacks_contents(repo_path) {
        Ok(true) => Error::ContentNotCloned,
        Ok(false) => error,
        Err(unreadable) => unreadable,
    }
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
    let mut completed = HashSet::new();
    let mut walk = source.revwalk().map_err(failed)?;
    for oid in shallow_boundaries(repo)? {
        match source.find_commit(oid) {
            Ok(_) => {
                walk.push(oid).map_err(failed)?;
                completed.insert(oid);
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(failed(error)),
        }
    }
    let mut pack = source.packbuilder().map_err(failed)?;
    let mut copied = HashSet::new();
    for oid in walk {
        checkpoint()?;
        let oid = oid.map_err(failed)?;
        pack.insert_commit(oid).map_err(failed)?;
        copied.insert(oid);
    }
    for reference in source.references_glob(TAG_REFS).map_err(failed)? {
        let Some(target) = reference.map_err(failed)?.target() else { continue };
        match source.find_tag(target) {
            Ok(tag) if copied.contains(&tag.target_id()) => {
                pack.insert_object(target, None).map_err(failed)?;
            }
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(failed(error)),
        }
    }
    if pack.object_count() > 0 {
        let packs = repo.commondir().join(OBJECTS_DIRECTORY).join(PACK_DIRECTORY);
        fs::create_dir_all(&packs).map_err(io_failed)?;
        pack.write(&packs, PACK_MODE).map_err(failed)?;
    }
    let reached = source_cut.intersection(&copied).copied().collect();
    replace_shallow_file(repo, &completed, reached)
}

fn replace_shallow_file(
    repo: &Repository,
    completed: &HashSet<Oid>,
    mut still_cut: BTreeSet<Oid>,
) -> Result<(), Error> {
    let path = shallow_path(repo);
    let lock = path.with_extension(LOCK_EXTENSION);
    let mut file =
        fs::OpenOptions::new().write(true).create_new(true).open(&lock).map_err(io_failed)?;
    let published = shallow_boundaries(repo).and_then(|current| {
        still_cut.extend(current.into_iter().filter(|oid| !completed.contains(oid)));
        if still_cut.is_empty() {
            return fs::remove_file(&path).and_then(|()| fs::remove_file(&lock)).map_err(io_failed);
        }
        let lines: String = still_cut.iter().map(|oid| format!("{oid}\n")).collect();
        file.write_all(lines.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&lock, &path))
            .map_err(io_failed)
    });
    if let Err(error) = published {
        fs::remove_file(&lock).map_err(io_failed)?;
        return Err(error);
    }
    Ok(())
}
