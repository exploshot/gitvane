use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use git2::{Oid, Repository};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::atomic_write::{holds, publish_if_matches};
use crate::checkout_filters::{recovery_path, refresh_index};
use crate::discard::{GITLINK_MODE, LINK_MODE};
use crate::external_filter::{FilterUse, with_filter_session};
use crate::lfs_fetch::LfsFile;
use crate::lfs_pointer::{LfsObject, committed_pointer};
use crate::lfs_server::LfsPermission;
use crate::path_identity::encode;
use crate::repository::git_err;
use crate::validation::validated_oid;

const OPERATION: &str = "lfs_fill";
const STAGE_MASK: u16 = 0x3000;

struct Waiting {
    file: LfsFile,
    blob: Oid,
    target: PathBuf,
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn unusable(path: &Path, error: &std::io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: error.to_string() }
}

pub fn fill_lfs_pointers(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    wanted: Option<&[LfsFile]>,
    permission: Option<LfsPermission>,
) -> Result<usize, Error> {
    let wanted: Option<HashMap<&Path, &str>> = wanted.map(|files| {
        files.iter().map(|file| (file.path.as_path(), file.blob_oid.as_str())).collect()
    });
    fill(repo_path, environment, permission, &|path, blob| match &wanted {
        Some(wanted) => wanted.get(path).is_some_and(|known| *known == blob.to_string()),
        None => true,
    })
}

pub fn fill_stored_lfs_object(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    blob_oid: &str,
) -> Result<usize, Error> {
    let stored = validated_oid(blob_oid)?;
    fill(repo_path, environment, None, &|_, blob| blob == stored)
}

fn fill(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    permission: Option<LfsPermission>,
    is_wanted: &dyn Fn(&Path, Oid) -> bool,
) -> Result<usize, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let (waiting, refused) = unchanged_pointers(&repo, is_wanted)?;
    let targets: Vec<_> =
        waiting.iter().map(|waiting| (waiting.file.path.clone(), waiting.blob)).collect();
    let mut written = Vec::new();
    let filled =
        with_filter_session(&repo, environment, FilterUse::Checkout, &|| Ok(()), |session| {
            session.permit_lfs(permission);
            session.request_early(&repo, &targets)?;
            for (file, reason) in refused {
                session.leave_lfs(file, reason);
            }
            for Waiting { file, blob, target } in waiting {
                let blob = repo.find_blob(blob).map_err(failed)?;
                let content = repo.filter_to_worktree(&file.path, &blob).map_err(failed)?;
                if *content == *blob.content() {
                    continue;
                }
                match publish_if_matches(&target, &content, blob.content()) {
                    Ok(true) => written.push(encode(file.path.as_os_str().as_bytes())),
                    Ok(false) => {}
                    Err(error) => {
                        let reason = unusable(&target, &error);
                        session.leave_lfs(file, reason);
                    }
                }
            }
            Ok(())
        });
    if !written.is_empty() {
        refresh_index(&repo, environment, &written)?;
    }
    filled.map(|()| written.len())
}

type Pointers = (Vec<Waiting>, Vec<(LfsFile, Error)>);

fn unchanged_pointers(
    repo: &Repository,
    is_wanted: &dyn Fn(&Path, Oid) -> bool,
) -> Result<Pointers, Error> {
    let mut index = repo.index().map_err(failed)?;
    index.read(false).map_err(failed)?;
    let odb = repo.odb().map_err(failed)?;
    let (mut waiting, mut refused) = (Vec::new(), Vec::new());
    for entry in index.iter() {
        let path = Path::new(OsStr::from_bytes(&entry.path));
        if entry.flags & STAGE_MASK != 0
            || matches!(entry.mode, LINK_MODE | GITLINK_MODE)
            || !is_wanted(path, entry.id)
        {
            continue;
        }
        let Some(pointer) = committed_pointer(&odb, entry.id)? else { continue };
        let file = LfsFile {
            path: path.to_path_buf(),
            blob_oid: entry.id.to_string(),
            object: LfsObject::named_by(&pointer),
        };
        let blob = repo.find_blob(entry.id).map_err(failed)?;
        let unchanged = recovery_path(repo, &encode(&entry.path)).and_then(|target| {
            match holds(&target, blob.content()) {
                Ok(unchanged) => Ok(unchanged.then_some(target)),
                Err(error) => Err(unusable(&target, &error)),
            }
        });
        match unchanged {
            Ok(Some(target)) => waiting.push(Waiting { file, blob: entry.id, target }),
            Ok(None) => {}
            Err(reason) => refused.push((file, reason)),
        }
    }
    Ok((waiting, refused))
}
