use shared_errors::{UndoRejection, undo_limits};
use shared_types::{UndoKind, UndoOutcome, UndoStep, text_safety::sanitize};

pub const UNDO_LABEL: &str = "Undo";
pub const REDO_LABEL: &str = "Redo";
pub const UNDO_LOADING: &str = "Loading undo steps.";
pub const UNDO_UNAVAILABLE: &str = "Undo steps are unavailable.";
pub const UNDO_OPERATION_IN_PROGRESS: &str = "Finish the current Git operation first.";
pub const UNDO_BUSY: &str = "Wait for the current operation to finish.";
pub const UNDO_WAITS_FOR_COMMIT: &str = "Undo waits for the commit still running its hooks or signer. Cancel it in Background jobs if it waits for input.";
pub const UNDO_JOB: &str = "Undoing Git step";
pub const REDO_JOB: &str = "Redoing Git step";
pub const UNDO_FAILED: &str = "Could not undo the Git step.";
pub const REDO_FAILED: &str = "Could not redo the Git step.";
pub const REDO_ENDS_NOTE: &str = "The next commit or branch step ends Redo.";
pub const UNDO_FILES_WARNING: &str =
    "This step may change files and the index. Other local changes are kept.";
pub const UNDO_REMOTE_NOTE: &str = "These branches contained the commits at the last fetch. The commits stay there. Your branch may be behind. This does not push.";

pub fn undo_kind(kind: UndoKind) -> &'static str {
    match kind {
        UndoKind::Commit => "Commit",
        UndoKind::Amend => "Amend commit",
        UndoKind::MergeCommit => "Merge commit",
        UndoKind::ResetSoft => "Soft reset",
        UndoKind::ResetMixed => "Mixed reset",
        UndoKind::ResetHard => "Hard reset",
        UndoKind::Merge => "Merge",
        UndoKind::Rebase => "Rebase",
        UndoKind::Checkout => "Checkout",
        UndoKind::CreateBranch => "Create branch",
        UndoKind::RenameBranch => "Rename branch",
        UndoKind::DeleteBranch => "Delete branch",
        UndoKind::CreateTag => "Create tag",
        UndoKind::DeleteTag => "Delete tag",
        UndoKind::StashSave => "Save stash",
        UndoKind::StashApply => "Apply stash",
        UndoKind::StashDrop => "Drop stash",
        UndoKind::StashPop => "Pop stash",
        UndoKind::CherryPick => "Cherry-pick",
        UndoKind::Revert => "Revert",
        UndoKind::HistoryEdit => "Edit history",
    }
}

pub fn undo_step(step: &UndoStep, redo: bool) -> String {
    let action = if redo { REDO_LABEL } else { UNDO_LABEL };
    let text = described_step(action, step);
    match step.ref_effect.as_ref().and_then(|effect| effect.describe(redo)) {
        Some(effect) => format!("{text}: {}", sanitize(&effect)),
        None => text,
    }
}

fn described_step(action: &str, step: &UndoStep) -> String {
    let kind = undo_kind(step.kind);
    if step.label.is_empty() {
        format!("{action}: {kind}")
    } else {
        format!("{action}: {kind} “{}”", sanitize(&step.label))
    }
}

pub fn undo_result(outcome: &UndoOutcome, redo: bool) -> String {
    let action = if redo { "Redone" } else { "Undone" };
    let mut text = format!("{}.", described_step(action, &outcome.step));
    if let Some(stash) = &outcome.kept_stash {
        text.push_str(&format!(" Switch stash kept: {stash}."));
    }
    for warning in &outcome.warnings {
        text.push(' ');
        text.push_str(warning);
    }
    text
}

fn ref_target(value: &str) -> String {
    if let Some(branch) = value.strip_prefix("refs/heads/") {
        format!("branch {branch}")
    } else if let Some(tag) = value.strip_prefix("refs/tags/") {
        format!("tag {tag}")
    } else {
        crate::model::short_oid(value)
    }
}

fn ref_moved(name: &str, expected: Option<&str>, actual: Option<&str>) -> String {
    let head = name == "HEAD";
    let subject = if head {
        "The checkout".to_owned()
    } else if let Some(branch) = name.strip_prefix("refs/heads/") {
        format!("Branch {branch}")
    } else if let Some(tag) = name.strip_prefix("refs/tags/") {
        format!("Tag {tag}")
    } else {
        name.to_owned()
    };
    let now = match actual {
        None => "was deleted".to_owned(),
        Some(value) if value.starts_with("refs/") => format!("is now on {}", ref_target(value)),
        Some(value) => format!("now points at {}", ref_target(value)),
    };
    let remedy = match expected {
        None => "delete it".to_owned(),
        Some(value) if head => format!("check out {}", ref_target(value)),
        Some(value) if actual.is_none() => format!("create it again at {}", ref_target(value)),
        Some(value) => format!("set it back to {}", ref_target(value)),
    };
    format!("{subject} {now} since this step. Nothing changed; to try again, first {remedy}.")
}

pub fn undo_rejection(reason: &UndoRejection) -> String {
    let text = match reason {
        UndoRejection::NothingToUndo => {
            format!("There is nothing to undo ({}).", undo_limits())
        }
        UndoRejection::NothingToRedo => "There is nothing to redo.".to_owned(),
        UndoRejection::RefMoved { name, expected, actual } => {
            ref_moved(name, expected.as_deref(), actual.as_deref())
        }
        UndoRejection::OperationInProgress => UNDO_OPERATION_IN_PROGRESS.to_owned(),
        UndoRejection::LocalChanges { paths, total } => {
            format!("Local changes block this step ({total} paths): {}.", paths.join(", "))
        }
        UndoRejection::CheckedOutElsewhere { branch, worktree_path } => {
            format!("{branch} is checked out at {worktree_path}.")
        }
        UndoRejection::Interrupted { .. } => {
            "The last step was interrupted and cannot be undone or redone.".to_owned()
        }
        UndoRejection::ObjectsMissing => "Git objects needed for this step are missing.".to_owned(),
        UndoRejection::UnsupportedFormat { version } => {
            format!("Undo format {version} is not supported.")
        }
        UndoRejection::EntryChanged => {
            "The undo step changed or is unavailable. Refresh and try again.".to_owned()
        }
        UndoRejection::NeedsConfirmation { remotes } => {
            format!("{UNDO_REMOTE_NOTE} {}", remotes.join(", "))
        }
        UndoRejection::UnsupportedEffect { effect } => {
            format!("This step cannot be reversed exactly: {effect}.")
        }
        UndoRejection::DeletionNotRecordable { .. } => {
            "The branch was kept because undo could not record its deletion.".to_owned()
        }
        UndoRejection::DeletedWithoutUndo { branch, tip } => {
            format!(
                "{branch} was deleted without an undo step. To restore it, open {} in {}, choose {} \
                 and create the branch {branch} from {tip}.",
                super::management::MANAGE_WORKTREES,
                super::management::MANAGE_REPOSITORY,
                super::worktrees_modal::WORKTREES_NEW,
            )
        }
    };
    sanitize(&text)
}
