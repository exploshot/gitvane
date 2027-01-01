use shared_types::account_registry::{ConfiguredModel, ModelKeyCheck};
use shared_types::bisect::BisectRunStop;
use shared_types::subtree::SubtreeProvenanceSkips;
use shared_types::text_safety::sanitize;
use shared_types::{PullRequestBranch, PullRequestHeadSource, UndoRefEffect};

use crate::copy;

const LIST_SEPARATOR: &str = ", ";

pub fn bisect_stop(stop: &BisectRunStop) -> String {
    match stop {
        BisectRunStop::CommandNotRunnable { exit_code } => {
            copy::bisect_stop_not_runnable(exit_code)
        }
        BisectRunStop::ExitCode { exit_code } => copy::bisect_stop_exit(exit_code),
        BisectRunStop::Signal { signal } => copy::bisect_stop_signal(signal),
        BisectRunStop::TimedOut => copy::BISECT_STOP_TIMED_OUT.to_owned(),
        BisectRunStop::StartFailed { reason } => copy::bisect_stop_start_failed(sanitize(reason)),
    }
}

pub fn checked_out(
    branch: &PullRequestBranch,
    taken_name: Option<&str>,
    head: &PullRequestHeadSource,
    maintainers_can_edit: Option<bool>,
) -> Option<String> {
    let mut sentences = Vec::new();
    sentences.extend(taken_name.map(|taken| copy::checked_out_as(&branch.branch_name, taken)));
    if branch.local_commits {
        sentences.push(copy::CHECKED_OUT_DIFFERS.to_owned());
    }
    match head {
        PullRequestHeadSource::Tracked { .. } => {}
        PullRequestHeadSource::Unknown {} => {
            sentences.push(copy::CHECKED_OUT_SOURCE_UNKNOWN.to_owned());
        }
        PullRequestHeadSource::Fork { path, branch, .. } => {
            sentences.push(copy::checked_out_push_target(path, branch));
            sentences.extend(maintainers_can_edit.map(|editable| match editable {
                true => copy::CHECKED_OUT_MAINTAINERS_CAN_EDIT.to_owned(),
                false => copy::CHECKED_OUT_MAINTAINERS_CANNOT_EDIT.to_owned(),
            }));
        }
    }
    (!sentences.is_empty()).then(|| sentences.join(" "))
}

pub fn undo_effect(effect: &UndoRefEffect, redo: bool) -> Option<String> {
    let UndoRefEffect { name, before, after, additional_refs } = effect;
    let (from, to) = if redo { (before, after) } else { (after, before) };
    let text = match (from, to, redo) {
        (Some(from), Some(to), true) => copy::undo_effect_moves(name, from, to),
        (Some(from), Some(to), false) => copy::undo_effect_moves_back(name, from, to),
        (None, Some(to), true) => copy::undo_effect_creates(name, to),
        (None, Some(to), false) => copy::undo_effect_brings_back(name, to),
        (Some(_), None, _) => copy::undo_effect_removes(name),
        (None, None, _) => return None,
    };
    Some(match additional_refs {
        0 => text,
        more => copy::undo_effect_more(text, more),
    })
}

pub fn subtree_skips(skips: &SubtreeProvenanceSkips) -> Vec<String> {
    [
        (skips.malformed_trailers, copy::subtree_skipped_trailers(skips.malformed_trailers)),
        (skips.missing_split_tips, copy::subtree_skipped_split_tips(skips.missing_split_tips)),
        (skips.unpeelable_refs, copy::subtree_skipped_refs(skips.unpeelable_refs)),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(_, line)| line)
    .collect()
}

pub fn conflict_location(paths: &[String]) -> String {
    let (named, more) =
        paths.split_at(paths.len().min(shared_errors::MAX_DISPLAYED_CONFLICT_PATHS));
    let named = named.join(LIST_SEPARATOR);
    match (paths.len(), more.len()) {
        (0, _) => String::new(),
        (_, 0) => format!(" {}", copy::conflict_location(named)),
        (_, more) => format!(" {}", copy::conflict_location_more(named, more)),
    }
}

pub fn key_check(check: &ModelKeyCheck) -> String {
    let credit = match check.credit_remaining {
        Some(credit) => copy::key_check_credit(format!("{credit:.2}")),
        None => copy::KEY_CHECK_CREDIT_UNKNOWN.to_owned(),
    };
    let accepted = copy::key_check_accepted(check.models, credit);
    match check.configured_model {
        ConfiguredModel::NotChecked | ConfiguredModel::Found => accepted,
        ConfiguredModel::Missing => copy::key_check_model_missing(accepted),
        ConfiguredModel::WithoutTools => copy::key_check_without_tools(accepted),
    }
}
