use std::io::ErrorKind;
use std::path::Path;

use futures_util::StreamExt as _;
use jj_lib::backend::TreeValue;
use jj_lib::matchers::EverythingMatcher;
use jj_lib::merged_tree::MergedTree;
use jj_lib::repo_path::{RepoPath, RepoPathBuf, RepoPathComponent};
use shared_errors::{Error, JujutsuRefusal};

use crate::JujutsuRepository;
use crate::read::{refused, unreadable};

const NAMED_FILES: usize = 10;
const SEPARATOR: &str = ", ";

impl JujutsuRepository {
    pub(crate) async fn require_free_places(
        &self,
        now: &MergedTree,
        next: &MergedTree,
    ) -> Result<(), Error> {
        let mut entries = now.diff(next, &EverythingMatcher);
        let mut taken = Vec::new();
        while let Some(entry) = entries.next().await {
            let values = entry.values.map_err(unreadable)?;
            let submodule =
                |value: Option<&TreeValue>| matches!(value, Some(TreeValue::GitSubmodule(_)));
            if values.after.is_absent()
                || submodule(values.after.as_normal())
                || (values.before.is_present() && !submodule(values.before.as_normal()))
            {
                continue;
            }
            if self.is_taken(now, &entry.path).await? {
                taken.push(entry.path.into_internal_string());
            }
        }
        if taken.is_empty() {
            return Ok(());
        }
        let more = taken.len().saturating_sub(NAMED_FILES);
        taken.truncate(NAMED_FILES);
        if more > 0 {
            taken.push(format!("+{more}"));
        }
        Err(refused(JujutsuRefusal::FilesInTheWay, taken.join(SEPARATOR)))
    }

    async fn is_taken(&self, now: &MergedTree, path: &RepoPath) -> Result<bool, Error> {
        let root = self.workspace.workspace_root();
        let mut parents =
            path.ancestors().skip(1).filter(|parent| !parent.is_root()).collect::<Vec<_>>();
        parents.reverse();
        for parent in parents {
            match is_folder(&parent.to_fs_path(root).map_err(unreadable)?)? {
                Some(true) => {}
                Some(false) => return is_untracked(now, parent).await,
                None => return Ok(false),
            }
        }
        match is_folder(&path.to_fs_path(root).map_err(unreadable)?)? {
            Some(true) => holds_untracked(root, now, path).await,
            Some(false) => Ok(true),
            None => Ok(false),
        }
    }
}

async fn holds_untracked(root: &Path, now: &MergedTree, path: &RepoPath) -> Result<bool, Error> {
    let mut folders: Vec<RepoPathBuf> = vec![path.to_owned()];
    while let Some(folder) = folders.pop() {
        let place = folder.to_fs_path(root).map_err(unreadable)?;
        let mut empty = true;
        for entry in std::fs::read_dir(place).map_err(unreadable)? {
            empty = false;
            let entry = entry.map_err(unreadable)?;
            let name = entry.file_name();
            let Some(name) = name.to_str().and_then(|name| RepoPathComponent::new(name).ok())
            else {
                return Ok(true);
            };
            let held = folder.join(name);
            if entry.file_type().map_err(unreadable)?.is_dir() {
                folders.push(held);
            } else if is_untracked(now, &held).await? {
                return Ok(true);
            }
        }
        if empty {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn is_untracked(now: &MergedTree, path: &RepoPath) -> Result<bool, Error> {
    Ok(now.path_value(path).await.map_err(unreadable)?.is_absent())
}

fn is_folder(path: &Path) -> Result<Option<bool>, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found.is_dir())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable(error)),
    }
}
