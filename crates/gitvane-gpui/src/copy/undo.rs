use super::{COMMON_REDO, COMMON_UNDO, UNDO_OPERATION_IN_PROGRESS, UNDO_REMOTE_NOTE};

use shared_errors::{UNDO_MAX_STEPS, UNDO_RETENTION_DAYS, UndoRejection};
use shared_types::{UndoKind, UndoOutcome, UndoStep, text_safety::sanitize};
use texts::outcomes::undo_effect;

pub fn undo_kind(kind: UndoKind) -> &'static str {
    match kind {
        UndoKind::Commit => "Commit",
        UndoKind::Amend => super::UNDO_KIND_AMEND.as_str(),
        UndoKind::MergeCommit => super::COMMON_MERGE_COMMIT.as_str(),
        UndoKind::ResetSoft => super::UNDO_KIND_RESET_SOFT.as_str(),
        UndoKind::ResetMixed => super::UNDO_KIND_RESET_MIXED.as_str(),
        UndoKind::ResetHard => super::COMMON_HARD_RESET.as_str(),
        UndoKind::Merge => "Merge",
        UndoKind::Rebase => "Rebase",
        UndoKind::Checkout => "Checkout",
        UndoKind::CreateBranch => super::UNDO_KIND_CREATE_BRANCH.as_str(),
        UndoKind::RenameBranch => super::COMMON_RENAME_BRANCH.as_str(),
        UndoKind::DeleteBranch => super::UNDO_KIND_DELETE_BRANCH.as_str(),
        UndoKind::CreateTag => super::COMMON_CREATE_TAG.as_str(),
        UndoKind::DeleteTag => super::COMMON_DELETE_TAG.as_str(),
        UndoKind::StashSave => super::UNDO_KIND_STASH_SAVE.as_str(),
        UndoKind::StashApply => super::COMMON_APPLY_STASH.as_str(),
        UndoKind::StashDrop => super::COMMON_DROP_STASH.as_str(),
        UndoKind::StashPop => super::COMMON_POP_STASH.as_str(),
        UndoKind::CherryPick => "Cherry-pick",
        UndoKind::Revert => "Revert",
        UndoKind::HistoryEdit => super::UNDO_KIND_HISTORY_EDIT.as_str(),
        UndoKind::EditCommit => super::UNDO_KIND_EDIT_COMMIT.as_str(),
        UndoKind::MoveBranch => super::COMMON_MOVE_BRANCH_FORWARD.as_str(),
        UndoKind::TrackBranch => super::UNDO_KIND_TRACK_BRANCH.as_str(),
        UndoKind::ExchangeBranches => super::UNDO_KIND_EXCHANGE_BRANCHES.as_str(),
        UndoKind::RemoveWorktree => super::MENU_REMOVE_WORKTREE.as_str(),
        UndoKind::Operation => super::UNDO_KIND_OPERATION.as_str(),
        UndoKind::SavedFolder => super::UNDO_KIND_SAVED_FOLDER.as_str(),
    }
}

pub fn undo_step(step: &UndoStep, redo: bool) -> String {
    let action = if redo { COMMON_REDO } else { COMMON_UNDO };
    let text = described_step(action.as_str(), step);
    match step.ref_effect.as_ref().and_then(|effect| undo_effect(effect, redo)) {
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
    let action = if redo { super::UNDO_REDONE } else { super::UNDO_UNDONE };
    let mut text = format!("{}.", described_step(action.as_str(), &outcome.step));
    if let Some(stash) = &outcome.kept_stash {
        text.push(' ');
        text.push_str(&super::undo_stash_kept(stash));
    }
    for warning in &outcome.warnings {
        text.push(' ');
        text.push_str(warning);
    }
    text
}

fn ref_target(value: &str) -> String {
    if let Some(branch) = value.strip_prefix("refs/heads/") {
        super::undo_target_branch(branch)
    } else if let Some(tag) = value.strip_prefix("refs/tags/") {
        super::undo_target_tag(tag)
    } else {
        crate::model::short_oid(value)
    }
}

fn ref_moved(name: &str, expected: Option<&str>, actual: Option<&str>) -> String {
    let head = name == "HEAD";
    let subject = if head {
        super::UNDO_SUBJECT_CHECKOUT.to_owned()
    } else if let Some(branch) = name.strip_prefix("refs/heads/") {
        super::undo_subject_branch(branch)
    } else if let Some(tag) = name.strip_prefix("refs/tags/") {
        super::undo_subject_tag(tag)
    } else {
        name.to_owned()
    };
    let moved = match actual {
        None => super::undo_moved_deleted(&subject),
        Some(value) if value.starts_with("refs/") => {
            super::undo_moved_switched(&subject, ref_target(value))
        }
        Some(value) => super::undo_moved_points(&subject, ref_target(value)),
    };
    let remedy = match expected {
        None => super::UNDO_REMEDY_DELETE.to_owned(),
        Some(value) if head => super::undo_remedy_checkout(ref_target(value)),
        Some(value) if actual.is_none() => super::undo_remedy_create(ref_target(value)),
        Some(value) => super::undo_remedy_reset(ref_target(value)),
    };
    format!("{moved} {remedy}")
}

pub fn undo_rejection(reason: &UndoRejection) -> String {
    let text = match reason {
        UndoRejection::NothingToUndo => {
            super::undo_nothing_to_undo(UNDO_RETENTION_DAYS, UNDO_MAX_STEPS)
        }
        UndoRejection::NothingToRedo => super::UNDO_NOTHING_TO_REDO.to_owned(),
        UndoRejection::Stopped { reason } => texts::errors::shown_reason(reason),
        UndoRejection::RefMoved { name, expected, actual } => {
            ref_moved(name, expected.as_deref(), actual.as_deref())
        }
        UndoRejection::OperationInProgress => UNDO_OPERATION_IN_PROGRESS.to_owned(),
        UndoRejection::LocalChanges { paths, total } => {
            super::undo_local_changes(total, paths.join(", "))
        }
        UndoRejection::CheckedOutElsewhere { branch, worktree_path } => {
            super::undo_checked_out(branch, worktree_path)
        }
        UndoRejection::Interrupted { .. } => super::UNDO_INTERRUPTED.to_owned(),
        UndoRejection::ObjectsMissing => super::UNDO_OBJECTS_MISSING.to_owned(),
        UndoRejection::UnsupportedFormat { version } => super::undo_unsupported_format(version),
        UndoRejection::EntryChanged => super::UNDO_ENTRY_CHANGED.to_owned(),
        UndoRejection::NeedsConfirmation { remotes } => {
            format!("{UNDO_REMOTE_NOTE} {}", remotes.join(", "))
        }
        UndoRejection::UnsupportedEffect { effect } => super::undo_unsupported_effect(effect),
        UndoRejection::DeletionNotRecordable { .. } => super::UNDO_NOT_RECORDABLE.to_owned(),
        UndoRejection::DeletedWithoutUndo { branch, tip } => super::undo_deleted_without_undo(
            branch,
            super::COMMON_WORKTREES,
            super::MANAGE_REPOSITORY,
            super::WORKTREES_NEW,
            tip,
        ),
    };
    sanitize(&text)
}
