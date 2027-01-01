use jj_lib::commit::Commit;
use jj_lib::object_id::ObjectId as _;
use jj_lib::op_store;
use jj_lib::op_store::OperationId;
use jj_lib::operation::Operation;
use jj_lib::ref_name::{REMOTE_NAME_FOR_LOCAL_GIT_REPO, WorkspaceName};
use jj_lib::repo::{MutableRepo, Repo as _, RepoLoader};
use jj_lib::view::View;
use shared_errors::{Error, JujutsuRefusal, UndoRejection, UndoStop};
use shared_types::UndoKind;

use crate::read::{contained, refused, unreadable};
use crate::{Checkpoint, JujutsuRepository};

pub(crate) const IMPORTED_HEAD: &str = "import git head";
pub(crate) const IMPORTED_REFERENCES: &str = "import git refs";
pub(crate) const EXCHANGED_REFERENCES: &str = "exchange bookmarks with the Git remote";
pub(crate) const NEW_COMMIT: &str = "new empty commit";
const UNDONE: &str = "undo: restore to operation ";
const REDONE: &str = "redo: restore to operation ";
const OWN_WORDS: [(&str, &str, UndoKind); 15] = [
    (EXCHANGED_REFERENCES, "", UndoKind::ExchangeBranches),
    (IMPORTED_REFERENCES, "", UndoKind::ExchangeBranches),
    (NEW_COMMIT, "", UndoKind::Checkout),
    ("commit ", "", UndoKind::Commit),
    ("describe commit ", "", UndoKind::Amend),
    ("edit commit ", "", UndoKind::EditCommit),
    ("abandon commit ", "", UndoKind::HistoryEdit),
    ("move commit ", "", UndoKind::HistoryEdit),
    ("split commit ", "", UndoKind::HistoryEdit),
    ("rebase ", " commits", UndoKind::HistoryEdit),
    ("create bookmark ", "", UndoKind::CreateBranch),
    ("delete bookmark ", "", UndoKind::DeleteBranch),
    ("point bookmark ", " to another commit", UndoKind::MoveBranch),
    ("track remote bookmark ", "", UndoKind::TrackBranch),
    ("forget workspace ", "", UndoKind::RemoveWorktree),
];
const RENAMED: (&str, &str) = ("rename bookmark ", " to ");
const MAX_STEPS: usize = 50;
const SHORT_ID_CHARACTERS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuStep {
    pub operation: String,
    pub kind: UndoKind,
    pub label: String,
    pub moves_files: bool,
    pub changed_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JujutsuSteps {
    pub latest: String,
    pub undo: Vec<JujutsuStep>,
    pub stop: Option<UndoStop>,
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
                Ok(found) => Some(self.shown(&found, true).await?),
                Err(_) => None,
            };
            let mut undo = Vec::new();
            let mut next = latest;
            let mut stop = None;
            while undo.len() < MAX_STEPS {
                checkpoint()?;
                let found = match step(loader, name, next, false).await? {
                    Ok(found) => found,
                    Err(UndoRejection::Stopped { reason }) => {
                        stop = Some(reason);
                        break;
                    }
                    Err(_) => break,
                };
                undo.push(self.shown(&found, false).await?);
                next = found.restored;
            }
            Ok(JujutsuSteps { latest: self.operation(), undo, stop, redo })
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
        let (kind, label) = if metadata.is_snapshot {
            (UndoKind::SavedFolder, String::new())
        } else {
            worded(&shortened(&metadata.description))
        };
        Ok(JujutsuStep {
            operation: step.target.id().hex(),
            kind,
            label,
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
    let found =
        step(base.loader(), name, base.operation().clone(), redo).await?.map_err(rejected)?;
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
    let now = found.now.store_view();
    let tags_arrived = found.target.metadata().description == EXCHANGED_REFERENCES;
    let local_tags = if tags_arrived || now.local_tags == then.local_tags {
        current.local_tags.clone()
    } else {
        then.local_tags.clone()
    };
    changed.set_view(op_store::View {
        local_tags,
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
) -> Result<Result<Step, UndoRejection>, Error> {
    let stopped = |reason| Ok(Err(UndoRejection::Stopped { reason }));
    let prefix = if redo { REDONE } else { UNDONE };
    let mut target = followed(loader, latest, prefix).await?;
    while !redo && let Some(earlier) = before_exchange(loader, &target).await? {
        target = earlier;
    }
    let metadata = target.metadata();
    let elsewhere = metadata.workspace_name.as_deref().is_some_and(|workspace| workspace != name);
    if redo && !metadata.description.starts_with(UNDONE) {
        return Ok(Err(UndoRejection::NothingToRedo));
    }
    if elsewhere {
        return stopped(UndoStop::OtherWorkspace);
    }
    let parents = target.parents().await.map_err(unreadable)?;
    let parent = match parents.as_slice() {
        [] => return Ok(Err(UndoRejection::NothingToUndo)),
        [parent] => parent,
        _ => return stopped(UndoStop::JoinedOperations),
    };
    let restored = followed(loader, parent.clone(), prefix).await?;
    let now = target.view().await.map_err(unreadable)?;
    let then = restored.view().await.map_err(unreadable)?;
    let drops_what_git_made = match metadata.description.as_str() {
        IMPORTED_HEAD => true,
        IMPORTED_REFERENCES => {
            now.local_bookmarks().ne(then.local_bookmarks())
                || now.local_tags().ne(then.local_tags())
        }
        _ => false,
    };
    if drops_what_git_made {
        return stopped(UndoStop::MadeWithGit);
    }
    if now.wc_commit_ids().keys().ne(then.wc_commit_ids().keys()) {
        return stopped(UndoStop::OtherWorkspace);
    }
    if then.get_wc_commit_id(name).is_none() {
        return Ok(Err(UndoRejection::NothingToUndo));
    }
    Ok(Ok(Step { target, now, restored, then }))
}

async fn before_exchange(
    loader: &RepoLoader,
    target: &Operation,
) -> Result<Option<Operation>, Error> {
    if target.metadata().description != EXCHANGED_REFERENCES {
        return Ok(None);
    }
    let parents = target.parents().await.map_err(unreadable)?;
    let [parent] = parents.as_slice() else {
        return Ok(None);
    };
    let earlier = followed(loader, parent.clone(), UNDONE).await?;
    let now = target.view().await.map_err(unreadable)?;
    let then = earlier.view().await.map_err(unreadable)?;
    let (now, then) = (now.store_view(), then.store_view());
    let same = now.local_bookmarks == then.local_bookmarks
        && now.local_tags == then.local_tags
        && now.wc_commit_ids == then.wc_commit_ids;
    Ok(same.then_some(earlier))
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

fn worded(description: &str) -> (UndoKind, String) {
    let one_word = |text: &str| !text.contains(' ');
    for (before, after, kind) in OWN_WORDS {
        let named = description.strip_prefix(before).and_then(|rest| rest.strip_suffix(after));
        if let Some(named) = named.filter(|named| one_word(named)) {
            return (kind, named.to_owned());
        }
    }
    let renamed = description.strip_prefix(RENAMED.0).and_then(|rest| rest.split_once(RENAMED.1));
    match renamed.filter(|(from, to)| one_word(from) && one_word(to)) {
        Some((from, to)) => (UndoKind::RenameBranch, format!("{from} → {to}")),
        None => (UndoKind::Operation, description.to_owned()),
    }
}

fn shortened(description: &str) -> String {
    let words = description.split(' ').map(|word| {
        let id =
            word.len() > SHORT_ID_CHARACTERS && word.bytes().all(|byte| byte.is_ascii_hexdigit());
        if id { &word[..SHORT_ID_CHARACTERS] } else { word }
    });
    words.collect::<Vec<_>>().join(" ")
}
