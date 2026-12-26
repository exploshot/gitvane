use shared_types::split_changes::{SplitBlock, SplitBlockKind};

use super::plural;

pub const SPLIT_OPEN: &str = "Split into commits";
pub const PALETTE_ACTION_SPLIT: &str = "Split changes into several commits";
pub const SPLIT_NOT_WHILE_AMENDING: &str = "Turn off Amend to split the changes into new commits.";
pub fn split_waits(operation: &str) -> String {
    format!("{operation} in progress. Split the changes once it is finished.")
}

pub const SPLIT_PLAN_RESET: &str = "The changes are no longer the ones in your plan. Your messages are kept; assign the changes again.";
pub const SPLIT_HINT: &str = "Select changes, then move them into a commit";
pub const SPLIT_ADD: &str = "Add commit";
pub const SPLIT_MOVE_HERE: &str = "Move here";
pub const SPLIT_UP: &str = "Move commit up";
pub const SPLIT_DOWN: &str = "Move commit down";
pub const SPLIT_JOIN: &str = "Join with the commit above";
pub const SPLIT_REMOVE: &str = "Remove commit";
pub const SPLIT_CLOSE: &str = "Close";
pub const SPLIT_CANCEL: &str = "Cancel";
pub const SPLIT_MESSAGE_PLACEHOLDER: &str = "Commit message";
pub const SPLIT_BODY: &str = "Edit the message body";
pub const SPLIT_BODY_PLACEHOLDER: &str = "Body (optional)";
pub const SPLIT_SUGGEST: &str = "Suggest with AI help";
pub const SPLIT_SUGGESTING: &str = "Suggesting";
pub const SPLIT_SUGGEST_UNDO: &str = "Undo suggestion";
pub const SPLIT_SUGGEST_FAILED: &str = "Could not suggest commits";
pub const JOB_SUGGESTING_SPLIT: &str = "Suggesting commits";
pub const SPLIT_LOADING: &str = "Reading the changes";
pub const SPLIT_EMPTY: &str = "There are no changes to split";
pub const SPLIT_LIST_FAILED: &str = "Could not read the changes to split";
pub const SPLIT_FAILED: &str = "Could not create the commits";
pub const SPLIT_HOOK_EDITED: &str = "A hook changed working files; its edits were kept";
pub const JOB_LISTING_SPLIT: &str = "Reading changes to split";
pub const JOB_SPLITTING: &str = "Creating commits";

pub fn split_create(count: usize) -> String {
    format!("Create {}", plural(count, "commit", "commits"))
}

pub fn split_created(count: usize) -> String {
    format!("{} created", plural(count, "commit", "commits"))
}

pub fn split_stopped(number: usize) -> String {
    format!("Stopped at commit {number}; the finished commits were kept")
}

pub fn split_rest(count: usize) -> String {
    format!("Not committed ({count})")
}

pub fn split_block(block: &SplitBlock) -> String {
    let kind = match block.kind {
        SplitBlockKind::Hunk => return format!("line {}", block.new_start),
        SplitBlockKind::Binary => "binary file",
        SplitBlockKind::File => "whole file",
        SplitBlockKind::Mode => "file mode",
        SplitBlockKind::Rename => "renamed",
        SplitBlockKind::Delete => "deleted",
        SplitBlockKind::Untracked => "new file",
    };
    kind.to_owned()
}

pub fn split_path(block: &SplitBlock) -> String {
    match &block.old_path {
        Some(old) => format!("{old} -> {}", block.path),
        None => block.path.clone(),
    }
}

pub fn split_body(subject: &str) -> String {
    format!("Body of: {subject}")
}
