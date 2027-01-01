use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use shared_errors::Error;

use crate::read::unreadable;
use crate::repository::Repository;
use crate::revision::Files;
use crate::{Change, Checkpoint, LoreChangedFile, LoreFileAction, Source, staged_files};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoreStagedFile {
    AsStaged,
    Changed,
    Gone,
    Back,
}

struct OnDisk {
    path: PathBuf,
    length: u64,
}

pub(crate) fn changes(
    root: &Path,
    mut index: Files,
    paths: &[String],
) -> Result<BTreeMap<String, Change>, Error> {
    let mut changes = BTreeMap::new();
    for path in paths {
        let before = index.remove(path).map(Source::Stored);
        let after = on_disk(root, path)?.map(|found| Source::Disk(found.path));
        let action = match (&before, &after) {
            (None, None) => continue,
            (None, Some(_)) => LoreFileAction::Added,
            (Some(_), None) => LoreFileAction::Deleted,
            (Some(_), Some(_)) => LoreFileAction::Modified,
        };
        let file = LoreChangedFile { path: path.clone(), moved_from: None, action };
        changes.insert(path.clone(), Change { file, before, after });
    }
    Ok(changes)
}

pub fn compare_staged(
    root: &Path,
    paths: &[String],
    checkpoint: Checkpoint<'_>,
) -> Result<BTreeMap<String, LoreStagedFile>, Error> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let repository = Repository::open(root, checkpoint)?;
    let (_, index) = staged_files(&repository)?;
    paths
        .iter()
        .map(|path| {
            checkpoint()?;
            let found = match (index.get(path), on_disk(root, path)?) {
                (None, None) => LoreStagedFile::AsStaged,
                (None, Some(_)) => LoreStagedFile::Back,
                (Some(_), None) => LoreStagedFile::Gone,
                (Some(node), Some(found)) => {
                    repository.store.allow_all_reads_again();
                    match repository.store.holds(&node.content, &found.path, found.length) {
                        Ok(true) => LoreStagedFile::AsStaged,
                        Ok(false) | Err(Error::Lore { .. }) => LoreStagedFile::Changed,
                        Err(error) => return Err(error),
                    }
                }
            };
            Ok((path.clone(), found))
        })
        .collect()
}

fn on_disk(root: &Path, path: &str) -> Result<Option<OnDisk>, Error> {
    let failed = |error: std::io::Error| unreadable(format!("{path}: {error}"));
    let plain = Path::new(path).components().all(|part| matches!(part, Component::Normal(_)));
    if !plain || path.is_empty() {
        return Err(unreadable(format!("'{path}' is not a path inside the repository")));
    }
    let full = root.join(path);
    let metadata = match std::fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(failed(error)),
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    let folder = full.parent().ok_or_else(|| unreadable(format!("'{path}' has no folder")))?;
    let inside =
        folder.canonicalize().map_err(failed)?.starts_with(root.canonicalize().map_err(failed)?);
    Ok(inside.then(|| OnDisk { path: full, length: metadata.len() }))
}
