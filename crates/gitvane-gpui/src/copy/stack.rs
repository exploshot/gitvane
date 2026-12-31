use super::{
    STACK_COLUMN_BRANCH, STACK_IMPORTS, STACK_STEP_CREATE_NATIVE, STACK_TOOL_GH_STACK,
    STACK_TOOL_GIT_BUTLER, STACK_TOOL_GRAPHITE, stack_branch_count,
};

use crate::symbols::{DOT_SEPARATOR, SPACED_ARROW, STACK_CHAIN_SEPARATOR};
use shared_errors::{Error, StackRejection};

pub const STACK_MERGE_MATCHED_COLUMNS: &[::texts::Text] =
    &[super::STACK_MERGE_MATCHED_COLUMNS_0, super::STACK_MERGE_MATCHED_COLUMNS_1];
pub const STACK_MERGE_UNMATCHED_COLUMNS: &[::texts::Text] =
    &[super::STACK_MERGE_UNMATCHED_COLUMNS_0];

pub const STACK_CANDIDATE_MAX_ADOPT_OVERLAPS: usize = 1;

pub const STACK_RESTORE_BRANCHES_SLUG: &str = "branches";

pub fn stack_failure(summary: &'static str, error: &Error) -> String {
    let Error::Stack { reason } = error else { return summary.to_owned() };
    match reason {
        StackRejection::StackSubmissionRemoteAhead { branch_name, .. } => {
            super::stack_failure_remote_ahead(summary, branch_name)
        }
        StackRejection::StackSubmissionAmbiguousChangeRequest { branch_name } => {
            super::stack_failure_ambiguous_request(summary, branch_name)
        }
        StackRejection::StackSubmissionBaseUnavailable { branch_name } => {
            super::stack_failure_base_unavailable(summary, branch_name)
        }
        _ => summary.to_owned(),
    }
}

pub fn stack_restore_removed_stack(first: &str, others: usize) -> String {
    match others {
        0 => super::stack_removed_with(first),
        _ => super::stack_removed_with_more(first, others),
    }
}

pub fn stack_rewritten_line(branch: &str, old: &str, new: &str) -> String {
    format!("{branch}: {old} \u{2192} {new}")
}

pub fn stack_ci_count(passed: i64, failed: i64, cancelled: Option<i64>, pending: i64) -> String {
    let settled = cancelled.into_iter().fold(passed + failed, i64::saturating_add);
    let total = settled + pending;
    match (failed, cancelled, pending) {
        (0, None | Some(0), 0) => super::stack_ci_passed(passed, total),
        (0, Some(cancelled), 0) => super::stack_ci_cancelled(cancelled, total),
        (failed, _, 0) => super::stack_ci_failed(failed, total),
        _ => super::stack_ci_running(settled, total),
    }
}

pub fn stack_more_pull_requests(count: usize) -> String {
    format!("+{count}")
}

pub fn stack_overview_count(count: usize, label: &str) -> String {
    format!("{count} {label}")
}

pub fn stack_built_on(trunk: &str, count: usize, fork: Option<&str>) -> String {
    let base = format!(
        "{}{DOT_SEPARATOR}{}",
        super::stack_built_on_text(trunk),
        stack_branch_count(count)
    );
    match fork {
        Some(fork) => format!("{base}{DOT_SEPARATOR}{}", super::stack_fork_point(fork)),
        None => base,
    }
}

pub fn stack_pull_request_chip(number: u64) -> String {
    format!("#{number}")
}

pub fn stack_ahead_behind_compact(ahead: u32, behind: u32) -> String {
    format!("+{ahead} / \u{2212}{behind}")
}

pub fn stack_operation_chip(kind: &str, state: &str) -> String {
    format!("{kind}{DOT_SEPARATOR}{state}")
}

pub fn stack_empty_import_sources() -> String {
    super::stack_empty_import_sources_text(
        STACK_TOOL_GRAPHITE,
        STACK_TOOL_GH_STACK,
        STACK_TOOL_GIT_BUTLER,
    )
}

pub fn stack_import_label(tool: shared_types::ForeignStackTool) -> String {
    format!("{STACK_IMPORTS}: {}", stack_tool_name(tool))
}

fn stack_tool_name(tool: shared_types::ForeignStackTool) -> ::texts::Text {
    match tool {
        shared_types::ForeignStackTool::GhStack => STACK_TOOL_GH_STACK,
        shared_types::ForeignStackTool::Graphite => STACK_TOOL_GRAPHITE,
        shared_types::ForeignStackTool::GitButler => STACK_TOOL_GIT_BUTLER,
    }
}

pub fn stack_import_binding(branch: &str, number: u64) -> String {
    format!("{branch} → #{number}")
}

pub fn stack_import_unsupported(tool: shared_types::ForeignStackTool, found: &str) -> String {
    super::stack_import_unsupported_text(stack_tool_name(tool), found)
}

pub fn stack_import_heading(tool: shared_types::ForeignStackTool) -> String {
    super::stack_import_heading_text(stack_tool_name(tool))
}

pub fn stack_import_handoff(tool: shared_types::ForeignStackTool) -> String {
    super::stack_import_handoff_text(stack_tool_name(tool))
}

pub fn stack_import_subject(label: &str, imported: usize, moved: &[&str]) -> String {
    match moved.is_empty() {
        true => format!("{label}: {}", stack_count(imported)),
        false => super::stack_import_subject_moves(label, stack_count(imported), moved.join(", ")),
    }
}

fn stack_count(count: usize) -> String {
    super::stack_count_text(count)
}

pub fn stack_import_issue(
    branch: &str,
    number: u64,
    reason: shared_types::StackImportVerificationReason,
) -> String {
    use shared_types::StackImportVerificationReason as Reason;
    let label = match reason {
        Reason::NoRemote => super::STACK_IMPORT_REASON_NO_REMOTE.as_str(),
        Reason::UnsupportedRemote => super::STACK_IMPORT_REASON_UNSUPPORTED_REMOTE.as_str(),
        Reason::NoMatchingAccount => super::STACK_IMPORT_REASON_NO_MATCHING_ACCOUNT.as_str(),
        Reason::NoMatchingRepository => super::STACK_IMPORT_REASON_NO_MATCHING_REPOSITORY.as_str(),
        Reason::NoMatchingRequest => super::STACK_IMPORT_REASON_NO_MATCHING_REQUEST.as_str(),
        Reason::BaseMismatch => super::STACK_IMPORT_REASON_BASE_MISMATCH.as_str(),
        Reason::Ambiguous => super::STACK_IMPORT_REASON_AMBIGUOUS.as_str(),
        Reason::ProviderUnavailable => super::STACK_IMPORT_REASON_PROVIDER_UNAVAILABLE.as_str(),
        Reason::RateLimited => super::STACK_IMPORT_REASON_RATE_LIMITED.as_str(),
        Reason::Unauthorized => super::STACK_IMPORT_REASON_UNAUTHORIZED.as_str(),
        Reason::Forbidden => super::STACK_IMPORT_REASON_FORBIDDEN.as_str(),
        Reason::ServerError => super::STACK_IMPORT_REASON_SERVER_ERROR.as_str(),
        Reason::NotFound => super::STACK_IMPORT_REASON_NOT_FOUND.as_str(),
    };
    format!("{branch} #{number}: {label}")
}

pub fn stack_submission_rejected_detail(
    first: &str,
    inconsistent: &[u64],
    unattempted: &[&str],
) -> String {
    let mut parts = vec![super::stack_first_rejection(first)];
    if !inconsistent.is_empty() {
        let numbers: Vec<String> = inconsistent.iter().map(|number| format!("#{number}")).collect();
        parts.push(super::stack_inconsistent_bindings(numbers.join(", ")));
    }
    if !unattempted.is_empty() {
        parts.push(super::stack_not_attempted(unattempted.join(", ")));
    }
    parts.join("; ")
}

pub fn stack_submission_uncertain_detail(
    uncertain: &str,
    confirmed: &[&str],
    unattempted: &[&str],
) -> String {
    let mut parts = vec![super::stack_uncertain_detail(uncertain)];
    if !confirmed.is_empty() {
        parts.push(super::stack_confirmed_detail(confirmed.join(", ")));
    }
    if !unattempted.is_empty() {
        parts.push(super::stack_not_attempted(unattempted.join(", ")));
    }
    parts.join("; ")
}

pub fn stack_anchor_decline(
    verdict: shared_types::StackSyntheticAnchorVerdict,
    merge_base: &str,
) -> Option<String> {
    use shared_types::StackSyntheticAnchorVerdict as Verdict;
    match verdict {
        Verdict::DeclinedUpstreamPartiallyMerged => {
            Some(super::stack_anchor_partially_merged(merge_base))
        }
        Verdict::DeclinedUpstreamRebaseMerged => {
            Some(super::stack_anchor_rebase_merged(merge_base))
        }
        Verdict::DeclinedForkPatchUnpaired => Some(super::stack_anchor_fork_unpaired(merge_base)),
        Verdict::Recovered | Verdict::Unrecorded => None,
    }
}

pub fn stack_collapse_explainer(
    verdict: shared_types::StackSyntheticAnchorVerdict,
    merge_base: &str,
    recovered_anchor: Option<&str>,
) -> String {
    if let Some(declined) = stack_anchor_decline(verdict, merge_base) {
        return declined;
    }
    match (verdict, recovered_anchor) {
        (shared_types::StackSyntheticAnchorVerdict::Recovered, Some(anchor)) => {
            super::stack_anchor_recovered(anchor, merge_base)
        }
        _ => super::stack_anchor_unreliable(merge_base),
    }
}

pub fn stack_chain_line(label: &str, chain: &[String]) -> String {
    format!("{label}: {}", chain.join(STACK_CHAIN_SEPARATOR))
}

pub fn stack_submission_action(action: &shared_types::StackSubmissionAction) -> String {
    use shared_types::StackSubmissionAction as Action;
    match action {
        Action::LeasePush { layer, .. } => super::stack_submit_push(&layer.branch_name),
        Action::CreateChangeRequest { branch_name, target_branch, .. } => {
            super::stack_submit_create_pr(branch_name, target_branch)
        }
        Action::RetargetBase { branch_name, .. } => super::stack_submit_retarget(branch_name),
        Action::UnstackPullRequest { branch_name, .. } => super::stack_submit_unstack(branch_name),
        Action::AddToNativeStack { branch_name, .. } => super::stack_submit_add_native(branch_name),
        Action::CreateNativeStack { .. } => STACK_STEP_CREATE_NATIVE.to_owned(),
    }
}

pub const GIT_LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
pub const STACK_SUBMISSION_COLUMNS: &[::texts::Text] = &[
    super::STACK_COLUMN_NUMBER,
    STACK_COLUMN_BRANCH,
    super::STACK_COLUMN_LOCAL_TIP,
    super::STACK_COLUMN_LEASE_FENCE,
    super::STACK_COLUMN_OBSERVED_REMOTE_TIP,
    super::STACK_COLUMN_PR_BASE,
];

pub fn stack_replaced(old: &str, new: &str) -> String {
    format!("{old}{}{new}", SPACED_ARROW)
}

pub fn stack_also_merges(parents: &[&str]) -> String {
    super::stack_also_merges_text(parents.join(", "))
}

pub fn stack_preview_result(moving: usize, conflicts: usize, waiting: usize) -> String {
    let moves = super::stack_preview_moves(moving);
    if conflicts == 0 {
        return super::stack_preview_no_conflicts(moves);
    }
    let waits = (waiting > 0).then(|| match conflicts {
        1 => super::stack_preview_waits_it(waiting),
        _ => super::stack_preview_waits_them(waiting),
    });
    let parts: Vec<String> = (moving > 0)
        .then_some(moves)
        .into_iter()
        .chain([super::stack_preview_conflicts(conflicts)])
        .chain(waits)
        .collect();
    parts.join(", ")
}

pub fn stack_preview_stays(count: usize) -> String {
    super::stack_preview_stays_text(count)
}

pub fn stack_preview_pushes(count: usize) -> String {
    match count {
        0 => super::STACK_PREVIEW_NO_PUSHES.as_str().to_owned(),
        _ => super::stack_preview_pushes_text(count),
    }
}

pub fn stack_land_queued(position: Option<i64>) -> String {
    match position {
        Some(position) => super::stack_land_queued_place(position),
        None => super::STACK_LAND_QUEUED_TEXT.as_str().to_owned(),
    }
}

pub fn stack_land_number(number: u64) -> String {
    format!("#{number}")
}

pub fn stack_land_subject(repository: &str, stack: &str) -> String {
    format!("{repository}: {stack}")
}

pub fn stack_merge_summary(kind: &str, matched: usize, unmatched: usize) -> String {
    [
        super::stack_merge_summary_kind(kind),
        super::stack_merge_summary_matched(matched),
        super::stack_merge_summary_unmatched(unmatched),
    ]
    .join(DOT_SEPARATOR)
}

pub fn stack_agent_resolution(path: &str, choice: &str) -> String {
    format!("{path}: {choice}")
}

pub fn stack_trunk_key(stack_id: &str, trunk: &str) -> String {
    format!("{stack_id}\u{1f}{trunk}")
}

pub fn stack_anchor_next(explanation: &str, next: &str) -> String {
    format!("{explanation} {next}")
}
