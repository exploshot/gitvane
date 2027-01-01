mod branch;
mod checkout;
mod commit;
mod conflicts;
pub mod dependency;
mod diff;
mod discard;
mod graph;
mod history;
mod lease;
mod log;
mod merge;
mod pr;
mod provider_compatibility;
mod rebase;
mod refs;
mod remote;
mod reset;
mod revert;
mod review_comments;
pub mod space;
pub mod stack;
mod stage;
mod stash;
mod status;
mod submodule;
mod subtree;
mod switch;
mod tag;
mod transport;
mod undo;
mod worktrees;

use crate::copy;
pub use branch::containment as branch_containment;
pub use branch::created as branch_created;
pub use branch::deleted as branch_deleted;
pub use branch::fast_forwarded as branch_fast_forwarded;
pub use branch::hygiene as branch_hygiene;
pub use branch::ordered_by_kind;
pub use branch::renamed as branch_renamed;
pub use branch::render as branches;
pub use branch::upstream_set as branch_upstream_set;
pub use checkout::render as checkout;
pub use commit::render as commit;
pub use conflicts::{
    list as conflicts_list, location as conflict_location, resolve as conflicts_resolve,
    unread as conflicts_unread,
};
pub use diff::{
    described as diff_described, hunks as diff_hunks, names as diff_names, patch as diff_patch,
    stats as diff_stats,
};
pub use discard::deleted as discard_deleted;
pub use discard::note as discard_note;
pub use discard::render as discards;
pub use discard::restored as discard_restored;
pub use graph::{GraphRefIndex, ref_index as graph_ref_index, render as graph};
pub use history::{
    finalized as history_finalized, purges as history_purges, report as history_report,
    undone as history_undone,
};
pub use lease::render as leases;
pub use log::{mark_labels, render as log};
pub use merge::render as merge;
pub use pr::{PIPELINE_IN_FORK, merge_options, merge_state, provider_review, provider_timeline};
pub use pr::{
    branch_review as pr_branch_review, deferred as pr_deferred, inbox as pr_inbox,
    inbox_filters as pr_inbox_filters, link as pr_link, local_repository as pr_local_repository,
    reverse_link as pr_reverse_link, review_tab as pr_review_tab,
    saved_view_matches as pr_saved_view_matches, saved_views as pr_saved_views,
    stale_remote_url as pr_stale_remote_url, sync_skipped as pr_sync_skipped,
};
pub use pr::{pull_request_list, pull_request_show};
pub use provider_compatibility::render as provider_compatibility;
pub use rebase::{
    REWRITE_CONFIRM_HELP, abort as rebase_abort, availability as rebase_availability,
    execution as rebase_execution, plan as rebase_plan, recoveries as rebase_recoveries,
};
pub use refs::{deleted as ref_deleted, set as ref_set};
pub use remote::render as remotes;
pub use reset::render as reset;
pub use revert::render as revert;
pub use review_comments::{bridge as review_bridge, lines as provider_comment_lines};
use shared_errors::ErrorClass;
pub use shared_types::text_safety::sanitize;
pub use stage::{intent_to_add, restored, staged, unstaged};
pub use stash::applied as stash_applied;
pub use stash::render as stashes;
pub use stash::saved as stash_saved;
pub use status::{RENAME_ARROW, engine_metrics, letter, profile_writer, render as status};
pub use submodule::{inspect as submodule_inspect, list as submodules};
pub use subtree::{entry as subtree_entry, list as subtrees, pushed as subtree_pushed};
pub use switch::local_changes as switch_local_changes;
pub use switch::render as switch;
pub use tag::render as tag_created;
pub use tag::{deleted as tag_deleted, list as tags};
use texts::Language;
use texts::errors::error_note;
pub use transport::{fetch, pull, push, push_delete, push_worktree_note, unchecked_locks};
pub use undo::render as undo_steps;
use unicode_width::UnicodeWidthStr;
pub use worktrees::overview as worktree_overview;
pub use worktrees::recovery as merge_cleanup_recovery;
pub use worktrees::recovery_hinting as merge_cleanup_recovery_hinting;
pub use worktrees::render as worktrees;
pub use worktrees::render_state as worktree_state;

const ERROR_PREFIX: &str = "error: ";
const COLUMN_GAP: &str = "  ";
const REPORT_TRUNCATION_NOTICE: &str =
    "\n[report truncated; use --json to inspect the structured result]\n";

const SHORT_SHA_LEN: usize = 7;

pub fn short_sha(sha: &str) -> String {
    sha.chars().take(SHORT_SHA_LEN).collect()
}

pub fn sanitized_line<const N: usize>(fields: [&str; N]) -> String {
    format!("{}\n", fields.map(sanitize).join(" "))
}

pub fn bounded_report(value: &str, limit_bytes: usize) -> String {
    let mut safe = sanitize(value);
    if safe.len() <= limit_bytes {
        return safe;
    }
    let notice = &REPORT_TRUNCATION_NOTICE[..REPORT_TRUNCATION_NOTICE.len().min(limit_bytes)];
    let mut end = limit_bytes - notice.len();
    while !safe.is_char_boundary(end) {
        end -= 1;
    }
    safe.truncate(end);
    safe.push_str(notice);
    safe
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub fn error(code: &str, class: ErrorClass, message: &str) -> String {
    match texts::language() {
        Language::English => format!("{ERROR_PREFIX}{}\n", sanitize(message)),
        Language::German => format!(
            "{} {}\n{COLUMN_GAP}{}\n",
            copy::COMMON_ERROR,
            error_note(code, class, message),
            sanitize(message)
        ),
    }
}

pub fn told(sentence: &str) -> String {
    format!("{} {}\n", copy::COMMON_ERROR, sanitize(sentence))
}

pub fn render_table<const C: usize>(
    title: &str,
    headers: [&str; C],
    mut rows: Vec<[String; C]>,
) -> String {
    rows.insert(0, headers.map(str::to_owned));
    let mut widths = [0; C];
    for row in &rows {
        for (width, value) in widths.iter_mut().zip(row) {
            *width = (*width).max(UnicodeWidthStr::width(value.as_str()));
        }
    }
    let mut output = format!("{title}\n");
    for row in rows {
        for (index, value) in row.iter().enumerate() {
            output.push_str(value);
            if index + 1 < C {
                output
                    .push_str(&" ".repeat(widths[index] - UnicodeWidthStr::width(value.as_str())));
                output.push_str(COLUMN_GAP);
            }
        }
        output.push('\n');
    }
    output
}
