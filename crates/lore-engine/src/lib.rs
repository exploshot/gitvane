mod session;

use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

use lore_base::types::Hash;
use lore_revision::change::{FileAction, NodeChange, NodeChangeState};
use lore_revision::filter::FilterMode;
use lore_revision::metadata::{CREATED_BY, MESSAGE, Metadata};
use lore_revision::repository::RepositoryContext;
use lore_revision::state::{self, State};
use lore_revision::{immutable, instance};
use shared_errors::{Error, LoreRefusal};

pub const MAX_HISTORY_REVISIONS: usize = 1_000;
pub const MAX_CHANGED_FILES: usize = 5_000;
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreRevision {
    pub id: String,
    pub number: u64,
    pub parents: Vec<String>,
    pub author: Option<String>,
    pub message: Option<String>,
    pub created_millis: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreHistory {
    pub revisions: Vec<LoreRevision>,
    pub more: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoreFileAction {
    Added,
    Modified,
    Deleted,
    Moved,
    Copied,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreChangedFile {
    pub path: String,
    pub moved_from: Option<String>,
    pub action: LoreFileAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreChangedFiles {
    pub files: Vec<LoreChangedFile>,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreFileContents {
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

pub fn history(root: &Path, limit: usize) -> Result<LoreHistory, Error> {
    session::read(root, async |repository| {
        let (mut revision, _) = instance::load_current_anchor_boxed(&repository)
            .await
            .map_err(|error| session::unreadable(&error))?;
        let limit = limit.min(MAX_HISTORY_REVISIONS);
        let mut revisions = Vec::new();
        while !revision.is_zero() && revisions.len() < limit {
            let state = load_state(&repository, revision).await?;
            revisions.push(describe(&repository, &state).await?);
            revision = state.parent_self();
        }
        Ok(LoreHistory { revisions, more: !revision.is_zero() })
    })
}

pub fn changed_files(root: &Path, revision: &str) -> Result<LoreChangedFiles, Error> {
    session::read(root, async |repository| {
        let changes = changes_of(&repository, revision).await?;
        let mut files = changes.iter().filter(|change| is_file(change));
        let listed = files.by_ref().take(MAX_CHANGED_FILES).map(changed_file).collect();
        Ok(LoreChangedFiles { files: listed, more: files.next().is_some() })
    })
}

pub fn file_contents(root: &Path, revision: &str, path: &str) -> Result<LoreFileContents, Error> {
    session::read(root, async |repository| {
        let changes = changes_of(&repository, revision).await?;
        let change = changes
            .iter()
            .find(|change| is_file(change) && change.path().as_str() == path)
            .ok_or_else(|| Error::Lore {
                refusal: LoreRefusal::Unreadable,
                detail: format!("the revision does not change '{path}'"),
            })?;
        let before = match change.action {
            FileAction::Add => None,
            _ => Some(content(&change.from).await?),
        };
        let after = match change.action {
            FileAction::Delete => None,
            _ => Some(content(&change.to).await?),
        };
        Ok(LoreFileContents { before, after })
    })
}

async fn load_state(
    repository: &Arc<RepositoryContext>,
    revision: Hash,
) -> Result<Arc<State>, Error> {
    State::deserialize(repository.clone(), revision).await.map_err(|error| {
        let missing = error.is_not_found()
            || error.is_address_not_found()
            || error.is_payload_not_found()
            || error.is_no_remote();
        session::failure(missing, error.is_oversized(), &error)
    })
}

async fn describe(
    repository: &Arc<RepositoryContext>,
    state: &State,
) -> Result<LoreRevision, Error> {
    let hash = state.metadata_hash();
    let metadata = if hash.is_zero() {
        None
    } else {
        let read = Metadata::deserialize(repository.clone(), hash).await;
        Some(read.map_err(|error| {
            let missing = error.is_address_not_found()
                || error.is_payload_not_found()
                || error.is_no_remote();
            session::failure(missing, error.is_oversized(), &error)
        })?)
    };
    let text = |key: &str| {
        metadata.as_ref().and_then(|found| found.get_string(key).ok()).map(str::to_owned)
    };
    Ok(LoreRevision {
        id: state.revision().to_string(),
        number: state.revision_number(),
        parents: [state.parent_self(), state.parent_other()]
            .into_iter()
            .filter(|parent| !parent.is_zero())
            .map(|parent| parent.to_string())
            .collect(),
        author: text(CREATED_BY),
        message: text(MESSAGE),
        created_millis: metadata.as_ref().and_then(|found| found.get_timestamp().ok()),
    })
}

async fn changes_of(
    repository: &Arc<RepositoryContext>,
    revision: &str,
) -> Result<Vec<NodeChange>, Error> {
    let revision = Hash::from_str(revision).map_err(|error| session::unreadable(&error))?;
    let after = load_state(repository, revision).await?;
    let before = load_state(repository, after.parent_self()).await?;
    state::diff_collect(
        repository.clone(),
        before,
        repository.clone(),
        after,
        None,
        FilterMode::empty(),
    )
    .await
    .map_err(|error| {
        let missing = error.is_not_found()
            || error.is_address_not_found()
            || error.is_payload_not_found()
            || error.is_no_remote();
        session::failure(missing, error.is_oversized(), &error)
    })
}

fn is_file(change: &NodeChange) -> bool {
    let side = match change.action {
        FileAction::Delete => &change.from,
        _ => &change.to,
    };
    !side.flags.is_directory_or_link()
}

fn changed_file(change: &NodeChange) -> LoreChangedFile {
    LoreChangedFile {
        path: change.path().as_str().to_owned(),
        moved_from: change.move_source().map(|path| path.as_str().to_owned()),
        action: match change.action {
            FileAction::Add => LoreFileAction::Added,
            FileAction::Delete => LoreFileAction::Deleted,
            FileAction::Move => LoreFileAction::Moved,
            FileAction::Copy => LoreFileAction::Copied,
            FileAction::Keep | FileAction::Graft => LoreFileAction::Modified,
        },
    }
}

async fn content(side: &NodeChangeState) -> Result<Vec<u8>, Error> {
    if side.address.hash.is_zero() {
        return Ok(Vec::new());
    }
    let repository = side.mapping.repository.clone();
    let options =
        immutable::read_options_from_repository(&repository).with_max_content_size(MAX_FILE_BYTES);
    immutable::read(repository, side.address, None, options)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| {
            let missing = error.is_address_not_found()
                || error.is_payload_not_found()
                || error.is_no_remote();
            session::failure(missing, error.is_oversized(), &error)
        })
}
