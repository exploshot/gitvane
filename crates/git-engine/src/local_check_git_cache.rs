use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;

use crate::repository::open_local_check_cache_repository;

const OPERATION: &str = "stage_local_check_git_revision";
const CACHE_MISSING: &str = "locked Git revision is not in the local Cargo cache";
const CACHE_LIMIT: &str = "locked Git revision exceeds the local check cache limit";
const ORIGIN: &str = "origin";
const FALLBACK_REF: &str = "refs/remotes/origin/HEAD";

pub fn stage_local_check_git_revision(
    cache: &Path,
    destination: &Path,
    source_url: &str,
    revision: &str,
    max_objects: usize,
    max_bytes: u64,
) -> Result<(usize, u64), Error> {
    let oid = Oid::from_str(revision).map_err(|error| cache_error(cache, error.to_string()))?;
    let entries = fs::read_dir(cache).map_err(|error| cache_error(cache, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| cache_error(cache, error.to_string()))?;
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| cache_error(&path, error.to_string()))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let source = open_local_check_cache_repository(&path)?;
        source.attach_pinned_object_database()?;
        let remote = source.repository.find_remote(ORIGIN);
        if !remote.is_ok_and(|remote| remote.url().is_ok_and(|url| url == source_url)) {
            continue;
        }
        if source.repository.find_commit(oid).is_err() {
            continue;
        }
        let name = path.file_name().ok_or_else(|| cache_error(&path, CACHE_MISSING))?;
        let target = destination.join(name);
        fs::create_dir_all(destination)
            .map_err(|error| cache_error(destination, error.to_string()))?;
        if !target.exists() {
            Repository::init_bare(&target)
                .map_err(|error| cache_error(&target, error.to_string()))?;
        }
        let staged = open_local_check_cache_repository(&target)?;
        staged.attach_pinned_object_database()?;
        staged.verify()?;
        match staged.repository.find_remote(ORIGIN) {
            Ok(remote) if remote.url().is_ok_and(|url| url == source_url) => {}
            Ok(_) => return Err(cache_error(&target, CACHE_MISSING)),
            Err(_) => {
                staged.verify()?;
                staged
                    .repository
                    .remote(ORIGIN, source_url)
                    .map_err(|error| cache_error(&target, error.to_string()))?;
            }
        }
        let mut seen = BTreeSet::new();
        let mut bytes = 0;
        copy_object(
            &source.repository,
            &staged.repository,
            oid,
            &mut seen,
            &mut bytes,
            max_objects,
            max_bytes,
        )?;
        let mut matching_ref = false;
        source.verify()?;
        let references = source
            .repository
            .references()
            .map_err(|error| cache_error(&path, error.to_string()))?;
        for reference in references {
            let reference = reference.map_err(|error| cache_error(&path, error.to_string()))?;
            if reference.target() != Some(oid) {
                continue;
            }
            let name = reference.name().map_err(|error| cache_error(&path, error.to_string()))?;
            staged.update_reference(name, oid)?;
            matching_ref = true;
        }
        if !matching_ref {
            staged.update_reference(FALLBACK_REF, oid)?;
        }
        staged.verify()?;
        return Ok((seen.len(), bytes));
    }
    Err(cache_error(cache, CACHE_MISSING))
}

fn copy_object(
    source: &Repository,
    destination: &Repository,
    oid: Oid,
    seen: &mut BTreeSet<String>,
    bytes: &mut u64,
    max_objects: usize,
    max_bytes: u64,
) -> Result<(), Error> {
    if !seen.insert(oid.to_string()) {
        return Ok(());
    }
    if seen.len() > max_objects {
        return Err(cache_error(source.path(), CACHE_LIMIT));
    }
    let source_odb = source.odb().map_err(|error| cache_error(source.path(), error.to_string()))?;
    let (size, kind) = source_odb
        .read_header(oid)
        .map_err(|error| cache_error(source.path(), error.to_string()))?;
    let next_bytes = bytes
        .checked_add(
            u64::try_from(size).map_err(|error| cache_error(source.path(), error.to_string()))?,
        )
        .ok_or_else(|| cache_error(source.path(), CACHE_LIMIT))?;
    if next_bytes > max_bytes {
        return Err(cache_error(source.path(), CACHE_LIMIT));
    }
    let object =
        source_odb.read(oid).map_err(|error| cache_error(source.path(), error.to_string()))?;
    if object.kind() != kind || object.data().len() != size {
        return Err(cache_error(source.path(), CACHE_MISSING));
    }
    *bytes = next_bytes;
    match object.kind() {
        ObjectType::Commit => {
            let commit = source
                .find_commit(oid)
                .map_err(|error| cache_error(source.path(), error.to_string()))?;
            copy_object(
                source,
                destination,
                commit.tree_id(),
                seen,
                bytes,
                max_objects,
                max_bytes,
            )?;
        }
        ObjectType::Tree => {
            let tree = source
                .find_tree(oid)
                .map_err(|error| cache_error(source.path(), error.to_string()))?;
            for entry in tree.iter() {
                if matches!(entry.kind(), Some(ObjectType::Blob | ObjectType::Tree)) {
                    copy_object(
                        source,
                        destination,
                        entry.id(),
                        seen,
                        bytes,
                        max_objects,
                        max_bytes,
                    )?;
                }
            }
        }
        ObjectType::Blob => {}
        _ => return Err(cache_error(source.path(), CACHE_MISSING)),
    }
    let target_odb =
        destination.odb().map_err(|error| cache_error(destination.path(), error.to_string()))?;
    let written = target_odb
        .write(object.kind(), object.data())
        .map_err(|error| cache_error(destination.path(), error.to_string()))?;
    if written != oid {
        return Err(cache_error(destination.path(), CACHE_MISSING));
    }
    Ok(())
}

fn cache_error(path: &Path, detail: impl Into<String>) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: detail.into() }
}
