use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use shared_errors::Error;

use crate::read::unreadable;
use crate::repository::Repository;
use crate::revision::Files;
use crate::{Change, Checkpoint, LoreChangedFile, LoreFileAction, Source, compare, staged_files};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoreStagedFile {
    AsStaged,
    Gone,
    Back,
}

pub(crate) fn staged(
    root: &Path,
    head: Files,
    mut index: Files,
) -> Result<BTreeMap<String, Change>, Error> {
    let mut on_disk_now = BTreeMap::new();
    for (path, _) in index.iter().filter(|(_, node)| node.is_staged()) {
        if let Some(found) = on_disk(root, path)? {
            on_disk_now.insert(path.clone(), found);
        }
    }
    index.retain(|path, node| !node.is_staged() || on_disk_now.contains_key(path));
    let mut changes = compare(head, index);
    for (path, found) in on_disk_now {
        if let Some(change) = changes.get_mut(&path) {
            change.after = Some(Source::Disk(found));
        }
    }
    Ok(changes)
}

pub(crate) fn changes(
    root: &Path,
    mut index: Files,
    paths: &[String],
) -> Result<BTreeMap<String, Change>, Error> {
    let mut changes = BTreeMap::new();
    for path in paths {
        let after = on_disk(root, path)?;
        let before = index.remove(path).map(|node| match &after {
            Some(found) if node.is_staged() && !node.is_conflicted() => Source::Disk(found.clone()),
            _ => Source::Stored(node),
        });
        let action = match (&before, &after) {
            (None, None) => continue,
            (None, Some(_)) => LoreFileAction::Added,
            (Some(_), None) => LoreFileAction::Deleted,
            (Some(_), Some(_)) => LoreFileAction::Modified,
        };
        let file = LoreChangedFile { path: path.clone(), moved_from: None, action };
        changes.insert(path.clone(), Change { file, before, after: after.map(Source::Disk) });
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
    let (_, index) = staged_files(&Repository::open(root, checkpoint)?)?;
    paths
        .iter()
        .map(|path| {
            checkpoint()?;
            let found = match (index.contains_key(path), on_disk(root, path)?) {
                (true, None) => LoreStagedFile::Gone,
                (false, Some(_)) => LoreStagedFile::Back,
                _ => LoreStagedFile::AsStaged,
            };
            Ok((path.clone(), found))
        })
        .collect()
}

fn on_disk(root: &Path, path: &str) -> Result<Option<PathBuf>, Error> {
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
    Ok(inside.then_some(full))
}
