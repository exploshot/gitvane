use shared_errors::{HostFailureCause, HostProblem, ReleaseRejection};
use shared_types::account_registry::{ConfiguredModel, ModelKeyCheck};
use shared_types::bisect::BisectRunStop;
use shared_types::history_purge::{KeptContent, KeptPlace};
use shared_types::review_order::ReviewRelationKind;
use shared_types::subtree::SubtreeProvenanceSkips;
use shared_types::text_safety::sanitize;
use shared_types::{PullRequestBranch, PullRequestHeadSource, UndoRefEffect};

use crate::sentences::{german, machine_refusal};
use crate::{Language, copy, language};

const LIST_SEPARATOR: &str = ", ";

pub fn relation_label(kind: ReviewRelationKind) -> crate::Text {
    match kind {
        ReviewRelationKind::SymbolDefUse => copy::RELATION_USES,
        ReviewRelationKind::ModuleImport => copy::RELATION_IMPORTS,
        ReviewRelationKind::TestSubject => copy::RELATION_TESTS,
        ReviewRelationKind::GeneratedFrom => copy::RELATION_GENERATED,
        ReviewRelationKind::ConfigConsumer => copy::RELATION_CONFIGURES,
        ReviewRelationKind::SiblingPath => copy::RELATION_SIBLING,
    }
}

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

pub fn kept_content(kept: &KeptContent) -> String {
    let path = &kept.path;
    let place = match kept.place {
        KeptPlace::ProtectedPack => copy::kept_protected_pack(path),
        KeptPlace::PartialClonePack => copy::kept_partial_clone_pack(path),
        KeptPlace::OtherRepository => copy::kept_other_repository(path),
    };
    copy::kept_content(kept.sources.join(LIST_SEPARATOR), place)
}

pub fn locks_unchecked(host: Option<&str>, reason: &str) -> String {
    match host {
        Some(host) => copy::push_locks_host(host, reason),
        None => copy::push_locks(reason),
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

pub fn release_rejection(reason: &ReleaseRejection) -> String {
    if language() == Language::English {
        return reason.to_string();
    }
    match reason {
        ReleaseRejection::PlanChanged {} => german::RELEASE_PLAN_CHANGED.to_owned(),
        ReleaseRejection::ApprovalNeeded {} => german::RELEASE_APPROVAL_NEEDED.to_owned(),
        ReleaseRejection::Moved { ref_name } => german::release_moved(ref_name),
        ReleaseRejection::AddressChanged { remote } => german::release_address_changed(remote),
        ReleaseRejection::TargetCheckedOut { branch, path } => {
            german::release_target_checked_out(branch, path)
        }
        ReleaseRejection::BranchMissing { branch } => german::release_branch_missing(branch),
        ReleaseRejection::Diverged { branch, local, remote } => {
            german::release_diverged(branch, local, remote)
        }
        ReleaseRejection::NotFastForward { from, to } => german::release_not_fast_forward(to, from),
        ReleaseRejection::MergeChanged { branch } => german::release_merge_changed(branch),
        ReleaseRejection::ConflictOpen { branch, worktree_path } => {
            german::release_conflict_open(branch, worktree_path)
        }
        ReleaseRejection::TagExists { tag, object } => german::release_tag_exists(tag, object),
        ReleaseRejection::UnsafeFetch { remote } => german::release_unsafe_fetch(remote),
        ReleaseRejection::PushRefused { ref_name, detail } => {
            german::release_push_refused(ref_name, detail)
        }
        ReleaseRejection::HookRefused { ref_name, detail } => {
            german::release_hook_refused(ref_name, detail)
        }
        ReleaseRejection::CommandNotApproved { node_id, .. } => {
            german::release_command_not_approved(node_id)
        }
        ReleaseRejection::CommandFailed {} => german::RELEASE_COMMAND_FAILED.to_owned(),
        ReleaseRejection::TargetReplaced { branch, released, found } => {
            german::release_target_replaced(branch, found, released)
        }
        ReleaseRejection::TargetNotMerged { branch, released, found } => {
            german::release_target_not_merged(branch, found, released)
        }
        ReleaseRejection::TooManyCommits { ref_name, total } => {
            german::release_too_many_commits(ref_name, total)
        }
    }
}

pub fn host_failure(cause: &HostFailureCause) -> String {
    if language() == Language::English {
        return cause.to_string();
    }
    let path = match cause.shown_path() {
        Some(path) => path,
        None => german::HOST_WORKING_FOLDER.to_owned(),
    };
    let problem = match cause.problem() {
        HostProblem::LinkLoop => german::host_link_loop(path),
        HostProblem::LinkOutside => german::host_link_outside(path),
        HostProblem::LinkIntoGitData => german::host_link_git_data(path),
        HostProblem::UnsupportedType => german::host_unsupported_type(path),
        HostProblem::HardLink => german::host_hard_link(path),
        HostProblem::OtherMount => german::host_other_mount(path),
        HostProblem::Changed => german::host_changed(path),
        HostProblem::Unreadable(None) => german::host_unreadable(path),
        HostProblem::Unreadable(Some(code)) => {
            german::host_unreadable_because(path, std::io::Error::from_raw_os_error(code))
        }
        HostProblem::HoldsCheckout => german::HOST_HOLDS_CHECKOUT.to_owned(),
        HostProblem::ForeignFolder => german::HOST_FOREIGN_FOLDER.to_owned(),
        HostProblem::PathUnusable => german::HOST_PATH_UNUSABLE.to_owned(),
        HostProblem::Refused(reason) => machine_refusal(reason),
        HostProblem::StepFailed => german::HOST_STEP_FAILED.to_owned(),
    };
    match cause.is_before_start() {
        true => german::host_not_started(problem),
        false => german::host_stopped(problem),
    }
}
