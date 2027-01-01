use crate::render_conflict_paths;

pub const UNDO_MAX_STEPS: usize = 200;
pub const UNDO_RETENTION_DAYS: i64 = 30;

fn undo_limits() -> String {
    format!("steps are kept for {UNDO_RETENTION_DAYS} days, at most {UNDO_MAX_STEPS}")
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum UndoStop {
    #[error(
        "undo stops here: the next step came from Git, and undoing it would lose a commit or branch made there"
    )]
    MadeWithGit,
    #[error(
        "undo stops here: two commands worked on this repository at the same time and their results were joined"
    )]
    JoinedOperations,
    #[error("undo stops here: the next step was made in another workspace; undo it there")]
    OtherWorkspace,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UndoRejection {
    #[error("nothing to undo; {}", undo_limits())]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    #[error("{reason}")]
    Stopped { reason: UndoStop },
    #[error("{name} moved since this step was recorded, so it cannot be undone")]
    RefMoved { name: String, expected: Option<String>, actual: Option<String> },
    #[error("repository has an operation in progress")]
    OperationInProgress,
    #[error(
        "local changes in {total} files would be overwritten: {}; commit or stash them first",
        render_conflict_paths(paths)
    )]
    LocalChanges { paths: Vec<String>, total: usize },
    #[error("branch {branch} is checked out in {worktree_path}")]
    CheckedOutElsewhere { branch: String, worktree_path: String },
    #[error("interrupted undo entry {entry_id} blocks this operation")]
    Interrupted { entry_id: String },
    #[error("objects required by this step are missing")]
    ObjectsMissing,
    #[error("unsupported undo format {version}")]
    UnsupportedFormat { version: u32 },
    #[error("undo entry changed or is unavailable in this worktree")]
    EntryChanged,
    #[error(
        "commits are on remote-tracking refs from the last fetch: {remotes:?}; they stay there; this does not push; confirm with --yes"
    )]
    NeedsConfirmation { remotes: Vec<String> },
    #[error("this step cannot be reversed exactly: {effect}")]
    UnsupportedEffect { effect: String },
    #[error("the branch was kept because undo could not record its deletion: {detail}")]
    DeletionNotRecordable { detail: String },
    #[error(
        "branch {branch} was deleted, but its undo step is incomplete; restore it by creating branch {branch} at {tip}; in the app: Manage worktrees, New worktree, New branch {branch} from {tip}"
    )]
    DeletedWithoutUndo { branch: String, tip: String },
}
