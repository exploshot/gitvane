use std::mem::discriminant;

use futures_util::StreamExt as _;
use jj_lib::backend::{CommitId, MergedTreeValue, MergedTreeValueExt as _, TreeValue};
use jj_lib::conflicts::{
    ConflictMarkerStyle, ConflictMaterializeOptions, MaterializedTreeValue,
    materialize_merge_result_to_bytes, materialize_tree_value,
};
use jj_lib::copies::{CopiesTreeDiffEntryPath, CopyOperation, CopyRecords};
use jj_lib::git_backend::GitBackend;
use jj_lib::matchers::EverythingMatcher;
use jj_lib::merge::Diff;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::RepoPath;
use jj_lib::store::Store;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::{DiffFileStatus, DiffFileSummary, DiffTarget};

use crate::beside_git::unreadable_git;
use crate::read::{contained, refused, unreadable};
use crate::{Checkpoint, JujutsuRepository};

pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
const NO_STAGING_AREA: &str = "a Jujutsu repository has no staging area";
const SUBMODULE_COMMIT: &str = "Subproject commit ";

#[derive(Clone, Debug)]
pub struct JujutsuChangedFile {
    pub path: String,
    pub summary: DiffFileSummary,
    pub conflicted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuFileContents {
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

pub struct JujutsuComparison {
    before: MergedTree,
    after: MergedTree,
    renames: CopyRecords,
}

impl JujutsuRepository {
    pub fn compare(
        &self,
        target: &DiffTarget,
        checkpoint: Checkpoint<'_>,
    ) -> Result<JujutsuComparison, Error> {
        contained(async {
            let store = self.repo.store();
            let (before, after) = match target {
                DiffTarget::EmptyTreeToTree { new_sha } => {
                    (store.empty_merged_tree(), self.resolve(new_sha).await?.tree())
                }
                DiffTarget::TreeToTree { old_sha, new_sha } => {
                    let (old, new) = (self.resolve(old_sha).await?, self.resolve(new_sha).await?);
                    let mut found =
                        store.get_copy_records(None, old.id(), new.id()).map_err(unreadable)?;
                    let mut renames = CopyRecords::default();
                    while let Some(record) = found.next().await {
                        checkpoint()?;
                        renames.add_records([record.map_err(unreadable)?]);
                    }
                    return Ok(JujutsuComparison {
                        before: old.tree(),
                        after: new.tree(),
                        renames,
                    });
                }
                DiffTarget::WorkdirToIndex => {
                    let files = self.working_files().await?;
                    (files.before, files.now)
                }
                DiffTarget::TreeToWorkdir { sha } => {
                    (self.tree_named(sha).await?, self.working_files().await?.now)
                }
                DiffTarget::IndexToHead | DiffTarget::TreeToIndex { .. } => {
                    return Err(Error::Validation { reason: NO_STAGING_AREA.to_owned() });
                }
            };
            Ok(JujutsuComparison::without_renames(before, after))
        })
    }

    async fn tree_named(&self, revision: &str) -> Result<MergedTree, Error> {
        match CommitId::try_from_hex(revision)
            .filter(|id| id.as_bytes().len() == self.repo.store().commit_id_length())
        {
            Some(id) => self.tree_at(&id).await,
            None => Ok(self.resolve(revision).await?.tree()),
        }
    }

    pub fn file_at(&self, revision: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
        contained(async { content(&self.resolve(revision).await?.tree(), path).await })
    }
}

impl JujutsuComparison {
    pub(crate) fn without_renames(before: MergedTree, after: MergedTree) -> Self {
        Self { before, after, renames: CopyRecords::default() }
    }

    pub fn files(&self, checkpoint: Checkpoint<'_>) -> Result<Vec<JujutsuChangedFile>, Error> {
        contained(self.changed(checkpoint))
    }

    pub fn contents(&self, file: &DiffFileSummary) -> Result<JujutsuFileContents, Error> {
        contained(async {
            let before = match &file.old_path {
                Some(path) => content(&self.before, path).await?,
                None => None,
            };
            let after = match &file.new_path {
                Some(path) => content(&self.after, path).await?,
                None => None,
            };
            Ok(JujutsuFileContents { before, after })
        })
    }

    pub(crate) async fn changed(
        &self,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Vec<JujutsuChangedFile>, Error> {
        let mut entries =
            self.before.diff_with_copies(&self.after, &EverythingMatcher, &self.renames);
        let mut files = Vec::new();
        while let Some(entry) = entries.next().await {
            checkpoint()?;
            let values = entry.values.map_err(unreadable)?;
            files.push(JujutsuChangedFile {
                path: entry.path.target().as_internal_file_string().to_owned(),
                conflicted: !values.after.is_resolved(),
                summary: summary(&entry.path, &values),
            });
        }
        Ok(files)
    }
}

fn summary(path: &CopiesTreeDiffEntryPath, values: &Diff<MergedTreeValue>) -> DiffFileSummary {
    let (in_before, in_after) = (values.before.is_present(), values.after.is_present());
    let status = match path.copy_operation() {
        Some(CopyOperation::Rename) => DiffFileStatus::Renamed,
        Some(CopyOperation::Copy) => DiffFileStatus::Copied,
        None if !in_before => DiffFileStatus::Added,
        None if !in_after => DiffFileStatus::Deleted,
        None => match (values.before.as_normal(), values.after.as_normal()) {
            (Some(before), Some(after)) if discriminant(before) != discriminant(after) => {
                DiffFileStatus::TypeChanged
            }
            _ => DiffFileStatus::Modified,
        },
    };
    let named = |path: &RepoPath| path.as_internal_file_string().to_owned();
    DiffFileSummary {
        old_path: in_before.then(|| named(path.source())),
        new_path: in_after.then(|| named(path.target())),
        status,
        similarity: None,
        identity: None,
    }
}

async fn content(tree: &MergedTree, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let path = RepoPath::from_internal_string(path).map_err(unreadable)?;
    let value = tree.path_value(path).await.map_err(unreadable)?;
    let store = tree.store();
    require_small(store, path, &value)?;
    let materialized =
        materialize_tree_value(store, path, value, tree.labels()).await.map_err(unreadable)?;
    let content = match materialized {
        MaterializedTreeValue::Absent | MaterializedTreeValue::Tree(_) => return Ok(None),
        MaterializedTreeValue::AccessDenied(error) => {
            return Err(refused(JujutsuRefusal::Unreadable, error.to_string()));
        }
        MaterializedTreeValue::File(mut file) => file.read_all(path).await.map_err(unreadable)?,
        MaterializedTreeValue::Symlink { target, .. } => target.into_bytes(),
        MaterializedTreeValue::GitSubmodule(id) => {
            format!("{SUBMODULE_COMMIT}{}\n", id.hex()).into_bytes()
        }
        MaterializedTreeValue::FileConflict(file) => {
            let options = ConflictMaterializeOptions {
                marker_style: ConflictMarkerStyle::Git,
                marker_len: None,
                merge: store.merge_options().clone(),
            };
            materialize_merge_result_to_bytes(&file.contents, &file.labels, &options).into()
        }
        MaterializedTreeValue::OtherConflict { id, labels } => id.describe(&labels).into_bytes(),
    };
    require_length(path, content.len() as u64)?;
    Ok(Some(content))
}

fn require_small(store: &Store, path: &RepoPath, value: &MergedTreeValue) -> Result<(), Error> {
    let Some(backend) = store.backend_impl::<GitBackend>() else {
        return Ok(());
    };
    let git = backend.git_repo();
    let mut length = 0_u64;
    for side in value.iter().flatten() {
        let bytes = match side {
            TreeValue::File { id, .. } => id.as_bytes(),
            TreeValue::Symlink(id) => id.as_bytes(),
            TreeValue::Tree(_) | TreeValue::GitSubmodule(_) => continue,
        };
        let mut id = git.object_hash().null();
        id.as_mut_slice().copy_from_slice(bytes);
        let header = git.find_header(id).map_err(unreadable_git)?;
        length = length.saturating_add(header.size());
    }
    require_length(path, length)
}

fn require_length(path: &RepoPath, length: u64) -> Result<(), Error> {
    if length <= MAX_FILE_BYTES as u64 {
        return Ok(());
    }
    Err(refused(
        JujutsuRefusal::TooLarge,
        format!("{} has {length} bytes", path.as_internal_file_string()),
    ))
}
