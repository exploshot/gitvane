use jj_lib::commit::Commit;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store;
use jj_lib::op_store::OperationId;
use jj_lib::operation::Operation;
use jj_lib::ref_name::{REMOTE_NAME_FOR_LOCAL_GIT_REPO, WorkspaceName};
use jj_lib::repo::{MutableRepo, Repo as _, RepoLoader};
use jj_lib::view::View;
use shared_errors::{Error, JujutsuRefusal, UndoRejection};

use crate::read::{contained, refused, unreadable};
use crate::{Checkpoint, JujutsuRepository};

pub(crate) const IMPORTED_REFERENCES: &str = "import git refs";
const UNDONE: &str = "undo: restore to operation ";
const REDONE: &str = "redo: restore to operation ";
const MAX_STEPS: usize = 50;
const SHORT_ID_CHARACTERS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuStep {
    pub operation: String,
    pub label: String,
    pub saves_folder: bool,
    pub moves_files: bool,
    pub changed_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuSteps {
    pub latest: String,
    pub undo: Vec<JujutsuStep>,
    pub redo: Option<JujutsuStep>,
}

struct Step {
    target: Operation,
    now: View,
    restored: Operation,
    then: View,
}

impl JujutsuRepository {
    pub fn undo_steps(&self, checkpoint: Checkpoint<'_>) -> Result<JujutsuSteps, Error> {
        contained(async {
            let (loader, name) = (self.repo.loader(), self.workspace.workspace_name());
            let latest = self.repo.operation().clone();
            let redo = match step(loader, name, latest.clone(), true).await? {
                Some(found) => Some(self.shown(&found, true).await?),
                None => None,
            };
            let mut undo = Vec::new();
            let mut next = latest;
            while undo.len() < MAX_STEPS {
                checkpoint()?;
                let Some(found) = step(loader, name, next, false).await? else {
                    break;
                };
                undo.push(self.shown(&found, false).await?);
                next = found.restored;
            }
            Ok(JujutsuSteps { latest: self.operation(), undo, redo })
        })
    }

    async fn shown(&self, step: &Step, redo: bool) -> Result<JujutsuStep, Error> {
        let named = if redo { &step.restored } else { &step.target };
        let named = origin(self.repo.loader(), named.clone()).await?;
        let mut folders = Vec::new();
        for view in [&step.now, &step.then] {
            if let Some(id) = view.get_wc_commit_id(self.workspace.workspace_name()) {
                folders.push(self.commit(id).await?.tree());
            }
        }
        let same = folders
            .windows(2)
            .all(|pair| pair[0].tree_ids_and_labels() == pair[1].tree_ids_and_labels());
        let metadata = named.metadata();
        Ok(JujutsuStep {
            operation: step.target.id().hex(),
            label: shortened(&metadata.description),
            saves_folder: metadata.is_snapshot,
            moves_files: !same,
            changed_at_ms: step.target.metadata().time.end.timestamp.0,
        })
    }
}

pub(crate) async fn restore(
    changed: &mut MutableRepo,
    name: &WorkspaceName,
    seen: &str,
    redo: bool,
) -> Result<(Commit, String), Error> {
    let rejected = |reason| Error::Undo { reason };
    let base = changed.base_repo().clone();
    if base.op_id().hex() != seen {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    let nothing = if redo { UndoRejection::NothingToRedo } else { UndoRejection::NothingToUndo };
    let found = step(base.loader(), name, base.operation().clone(), redo)
        .await?
        .ok_or_else(|| rejected(nothing.clone()))?;
    let current = base.view().store_view();
    let then = found.then.store_view();
    let mut remote_views = current.remote_views.clone();
    for (remote, view) in &mut remote_views {
        for (bookmark, reference) in &mut view.bookmarks {
            let before =
                then.remote_views.get(remote).and_then(|then| then.bookmarks.get(bookmark));
            if let Some(before) = before {
                reference.state = before.state;
            }
        }
    }
    changed.set_view(op_store::View {
        remote_views,
        git_refs: current.git_refs.clone(),
        git_heads: current.git_heads.clone(),
        ..then.clone()
    });
    let mut published = Vec::new();
    for (symbol, remote) in base.view().all_remote_bookmarks() {
        if symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO {
            for id in remote.target.present_adds() {
                published.push(base.store().get_commit_async(id).await.map_err(unreadable)?);
            }
        }
    }
    changed.add_heads(&published).await.map_err(unreadable)?;
    let folder = then.wc_commit_ids.get(name).ok_or_else(|| rejected(nothing))?;
    let folder = base.store().get_commit_async(folder).await.map_err(unreadable)?;
    let prefix = if redo { REDONE } else { UNDONE };
    Ok((folder, format!("{prefix}{}", found.restored.id().hex())))
}

async fn step(
    loader: &RepoLoader,
    name: &WorkspaceName,
    latest: Operation,
    redo: bool,
) -> Result<Option<Step>, Error> {
    let prefix = if redo { REDONE } else { UNDONE };
    let target = followed(loader, latest, prefix).await?;
    let metadata = target.metadata();
    let elsewhere = metadata.workspace_name.as_deref().is_some_and(|workspace| workspace != name);
    if elsewhere || (redo && !metadata.description.starts_with(UNDONE)) {
        return Ok(None);
    }
    let parents = target.parents().await.map_err(unreadable)?;
    let [parent] = parents.as_slice() else {
        return Ok(None);
    };
    let restored = followed(loader, parent.clone(), prefix).await?;
    let now = target.view().await.map_err(unreadable)?;
    let then = restored.view().await.map_err(unreadable)?;
    let deletes_what_git_made = metadata.description == IMPORTED_REFERENCES
        && now.local_bookmarks().any(|(name, _)| then.get_local_bookmark(name).is_absent());
    if then.get_wc_commit_id(name).is_none() || deletes_what_git_made {
        return Ok(None);
    }
    Ok(Some(Step { target, now, restored, then }))
}

async fn followed(
    loader: &RepoLoader,
    operation: Operation,
    prefix: &str,
) -> Result<Operation, Error> {
    let Some(id) = operation.metadata().description.strip_prefix(prefix) else {
        return Ok(operation);
    };
    let id =
        OperationId::try_from_hex(id).ok_or_else(|| refused(JujutsuRefusal::Unreadable, id))?;
    loader.load_operation(&id).await.map_err(unreadable)
}

async fn origin(loader: &RepoLoader, mut operation: Operation) -> Result<Operation, Error> {
    for _ in 0..MAX_STEPS {
        let before = operation.id().clone();
        operation = followed(loader, operation, UNDONE).await?;
        operation = followed(loader, operation, REDONE).await?;
        if *operation.id() == before {
            break;
        }
    }
    Ok(operation)
}

fn shortened(description: &str) -> String {
    let words = description.split(' ').map(|word| {
        let id =
            word.len() > SHORT_ID_CHARACTERS && word.bytes().all(|byte| byte.is_ascii_hexdigit());
        if id { &word[..SHORT_ID_CHARACTERS] } else { word }
    });
    words.collect::<Vec<_>>().join(" ")
}
