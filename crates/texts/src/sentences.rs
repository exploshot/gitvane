use shared_errors::{
    AccessRefusal, AgentRunError, BYTES_PER_MEGABYTE, CredentialHelperFailure, Error, HelperAnswer,
    JujutsuRefusal, LoreRefusal, MicroVmRefusal, PreviewImageRefusal, RebasedLeft, TransportCause,
    holders_in_held_reason, local_network_may_block,
};

use crate::errors::{german_note, shown, shown_reason};
use crate::outcomes::{conflict_location, host_failure, release_rejection};
use crate::{Language, Text, language};

pub(crate) mod german {
    include!(concat!(env!("OUT_DIR"), "/sentences.rs"));
}

const LIST_SEPARATOR: &str = ", ";

pub fn shown_failure(reason: &str) -> String {
    match (language(), holders_in_held_reason(reason)) {
        (Language::German, Some(holders)) => german::store_held_by_other_version(holders),
        _ => reason.to_owned(),
    }
}

pub fn of(error: &Error) -> Option<String> {
    if language() == Language::English {
        return None;
    }
    Some(match error {
        Error::Dispatch { source, .. } => return of(source),
        Error::Release { reason } => release_rejection(reason),
        Error::MicroVmHostRejected { cause } => host_failure(cause),
        Error::PushNonFastForward { branch_name, remote_name, .. } => {
            german::push_non_fast_forward(remote_name, branch_name)
        }
        Error::PushOverwriteRefused { branch_name, remote_name, .. } => {
            german::push_overwrite_refused(branch_name, remote_name)
        }
        Error::PushHookRejected { hook, remote_name, stderr, .. } => {
            german::push_hook_rejected(hook, remote_name, hook_output(stderr))
        }
        Error::HookRejected { hook, output, status, .. } => {
            german::hook_rejected(hook, status, hook_output(output))
        }
        Error::PushRejected { rejections, remote_name, .. } => {
            german::push_rejected(remote_name, joined(rejections))
        }
        Error::PushContentMissing { path, reason, .. } => {
            german::push_content_missing(path, shown_reason(reason))
        }
        Error::PushNameMismatch { branch, upstream_branch, .. } => {
            german::push_name_mismatch(branch, upstream_branch)
        }
        Error::RemoteBranchDeleteRefused { branch_name, remote_name, .. } => {
            german::remote_branch_delete_refused(branch_name, remote_name)
        }
        Error::RemoteBranchUnavailable { branch_name, remote_name, .. } => {
            german::remote_branch_unavailable(branch_name, remote_name)
        }
        Error::RemoteBranchDiverged { ahead, behind, branch_name, .. } => {
            german::remote_branch_diverged(branch_name, ahead, behind)
        }
        Error::Authentication { host, .. } => german::authentication(host),
        Error::Transport { cause, host, .. } => {
            german::transport(host, shown_reason(cause), network_hint(host, *cause))
        }
        Error::MissingCredential { host, .. } => german::missing_credential(host),
        Error::CredentialHelper { failure, helper, host, .. } => {
            german::credential_helper(helper, host, helper_failure(*failure))
        }
        Error::AutomaticFetchAsks { remote_name, .. } => german::automatic_fetch_asks(remote_name),
        Error::ProviderPermissionDenied { provider, .. } => {
            german::provider_permission_denied(provider)
        }
        Error::ProviderSignOnRequired { provider, .. } => {
            german::provider_sign_on_required(provider)
        }
        Error::ProviderAppBlocked { provider, .. } => german::provider_app_blocked(provider),
        Error::ProviderReconnectRequired { provider, .. } => {
            german::provider_reconnect_required(provider)
        }
        Error::ProviderAccountMismatch { provider, .. } => {
            german::provider_account_mismatch(provider)
        }
        Error::ProviderVersionBelowMinimum { minimum, provider, release, .. } => {
            german::provider_version_below_minimum(provider, release, minimum)
        }
        Error::ProviderRefused { detail, provider, status_code, .. } => {
            german::provider_refused(provider, status_code, detail)
        }
        Error::RebaseConflict { commit_oid, paths, .. } => {
            german::rebase_conflict(commit_oid, conflict_location(paths))
        }
        Error::MergeConflict { paths, .. } => german::merge_conflict(conflict_location(paths)),
        Error::PullConflict { paths, .. } => german::pull_conflict(conflict_location(paths)),
        Error::RebaseRangeContainsMerge { merge_oid, .. } => {
            german::rebase_range_contains_merge(merge_oid)
        }
        Error::MergeDriverFailed { detail, driver, path, .. } => {
            german::merge_driver_failed(driver, path, detail)
        }
        Error::CheckoutRefused { target, .. } => german::checkout_refused(target),
        Error::BranchMutationRefused { branch_name, detail, .. } => {
            german::branch_mutation_refused(branch_name, shown(detail))
        }
        Error::BranchRenameRefused { branch_name, detail, .. } => {
            german::branch_rename_refused(branch_name, shown(detail))
        }
        Error::BranchFastForwardRefused { branch_name, detail, .. } => {
            german::branch_fast_forward_refused(branch_name, shown(detail))
        }
        Error::BranchUpstreamRefused { branch_name, reason, upstream_ref, .. } => {
            german::branch_upstream_refused(branch_name, upstream_ref, shown_reason(reason))
        }
        Error::TagExists { tag_name, .. } => german::tag_exists(tag_name),
        Error::WorktreeBranchCheckedOut { branch_name, worktree_path, .. } => {
            german::worktree_branch_checked_out(branch_name, worktree_path)
        }
        Error::WorktreeRemoveDirtyCounts { modified, untracked, worktree_path, .. } => {
            german::worktree_remove_dirty(worktree_path, modified, untracked)
        }
        Error::WorktreeRemoveIgnored { count, worktree_path, .. } => {
            german::worktree_remove_ignored(worktree_path, count)
        }
        Error::WorktreeRemoveNested { nested_path, worktree_path, .. } => {
            german::worktree_remove_nested(worktree_path, nested_path)
        }
        Error::WorktreeRemoveLocked { worktree_path, .. } => {
            german::worktree_remove_locked(worktree_path)
        }
        Error::WorktreeOccupiedByAgent { owner, task_id, worktree_path, .. } => {
            german::worktree_occupied_by_agent(worktree_path, owner, task_id)
        }
        Error::StoreHeldByOtherVersion { holders } => german::store_held_by_other_version(holders),
        Error::RepositoryLeaseBusy { owner, task_id, worktree_path, .. } => {
            german::repository_lease_busy(owner, task_id, worktree_path)
        }
        Error::Jujutsu { refusal: JujutsuRefusal::FilesInTheWay, detail } => {
            german::jujutsu_files_in_the_way(detail)
        }
        Error::Jujutsu { refusal: JujutsuRefusal::Unrecorded, detail } => {
            german::jujutsu_unrecorded(detail)
        }
        Error::Jujutsu { refusal: JujutsuRefusal::Forgotten, detail } => {
            german::jujutsu_forgotten(detail)
        }
        Error::Jujutsu { refusal: JujutsuRefusal::GitPaused, detail } => {
            german::jujutsu_git_paused(detail)
        }
        Error::Lore { refusal: LoreRefusal::HostNotConfirmed, detail } => {
            german::lore_host_not_confirmed(detail)
        }
        Error::Lore { refusal: LoreRefusal::LinkInPath, detail } => {
            german::lore_link_in_path(detail)
        }
        Error::Lore { refusal: LoreRefusal::PathRefused, detail } => {
            german::lore_path_refused(detail)
        }
        Error::SigningFailed { detail, program, .. } => german::signing_failed(program, detail),
        Error::ProgramMissing { configured_by, program, .. } => {
            german::program_missing(program, configured_by)
        }
        Error::WorkingFileStale { path, .. } => german::working_file_stale(path),
        Error::CloneFolderMissing { folder, .. } => german::clone_folder_missing(folder),
        Error::RepositoryAlreadyExists { path, .. } => {
            german::repository_already_exists(path.display())
        }
        Error::AgentRun { reason: AgentRunError::NotFound { run_id, .. } } => {
            german::agent_run_not_found(run_id)
        }
        Error::AgentRun { reason: AgentRunError::LeaseOccupied { owner, task_id, .. } } => {
            german::agent_run_lease_occupied(owner, task_id)
        }
        Error::AgentRun { reason: AgentRunError::VmSignInRequired { account, tool, .. } } => {
            german::agent_run_vm_sign_in_required(tool, account)
        }
        Error::AgentRun { reason: AgentRunError::VmSignInsInUse { account, tool, .. } } => {
            german::agent_run_vm_sign_ins_in_use(tool, account)
        }
        Error::AgentRun {
            reason: AgentRunError::LimitAttemptsExhausted { attempts, run_id, .. },
        } => german::agent_run_limit_attempts_exhausted(run_id, attempts),
        Error::AgentRun {
            reason: AgentRunError::FilteredWorktreeUnavailable { driver, path_count, .. },
        } => german::agent_run_filtered_worktree_unavailable(driver, path_count),
        Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { head_commit, .. } } => {
            german::agent_run_fork_confirmation_required(head_commit)
        }
        Error::AgentRunHostOutdated { process, .. } => german::agent_run_host_outdated(process),
        Error::AgentRunHostStop { process, .. } => german::agent_run_host_stopping(process),
        Error::PreviewGuestBinaryMissing { executable, .. } => {
            german::preview_guest_binary_missing(executable)
        }
        Error::PreviewImage { image, refusal, .. } => {
            german::preview_image_refused(image, image_refusal(refusal))
        }
        Error::PreviewServiceFailed { service, .. } => german::preview_service_failed(service),
        Error::PreviewServiceRefused { reason, service, .. } => {
            german::preview_service_refused(service, shown(reason))
        }
        Error::PreviewScriptStopped { line, .. } => german::preview_script_stopped(line),
        Error::PreviewPortUnavailable { port, service, .. } => {
            german::preview_port_unavailable(port, service)
        }
        Error::MicroVmRefused { reason, .. } => german::microvm_refused(machine_refusal(reason)),
        Error::GuestImageAccessDenied { accounts, .. } => {
            german::guest_image_access_denied(accounts)
        }
        Error::AccountRefused { host, accounts, refusal, helper } => {
            let accounts = joined(accounts);
            let helper = helper_answer(helper);
            match refusal {
                AccessRefusal::SignIn => german::account_refused_sign_in(host, accounts, helper),
                AccessRefusal::Denied => german::account_refused_denied(host, accounts, helper),
                AccessRefusal::NotFound => {
                    german::account_refused_not_found(host, accounts, helper)
                }
            }
        }
        Error::RebasedLocalChanges { left } => match left {
            RebasedLeft::ConflictsKeptInStash => german::REBASED_CONFLICTS_IN_STASH,
            RebasedLeft::StagingNotRestored => german::REBASED_STAGING_NOT_RESTORED,
        }
        .to_owned(),
        Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { micro_vm_refusal: Some(reason), .. },
        } => german::microvm_refused(machine_refusal(reason)),
        _ => return german_note(&error.to_string()).map(str::to_owned),
    })
}

fn joined(items: &[impl ToString]) -> String {
    items.iter().map(ToString::to_string).collect::<Vec<_>>().join(LIST_SEPARATOR)
}

fn hook_output(text: &str) -> String {
    match text.trim() {
        "" => String::new(),
        text => format!(" {text}"),
    }
}

fn network_hint(host: &str, cause: TransportCause) -> String {
    match local_network_may_block(host, cause) {
        true => format!(" {}", german::NETWORK_HINT),
        false => String::new(),
    }
}

fn helper_failure(failure: CredentialHelperFailure) -> Text {
    match failure {
        CredentialHelperFailure::NotFound => german::HELPER_FAILURE_NOT_FOUND,
        CredentialHelperFailure::NotStarted => german::HELPER_FAILURE_NOT_STARTED,
        CredentialHelperFailure::Failed => german::HELPER_FAILURE_FAILED,
        CredentialHelperFailure::TimedOut => german::HELPER_FAILURE_TIMED_OUT,
    }
}

fn helper_answer(answer: &HelperAnswer) -> String {
    match answer {
        HelperAnswer::Missing => german::HELPER_MISSING.to_owned(),
        HelperAnswer::Refused => german::HELPER_REFUSED.to_owned(),
        HelperAnswer::Failed { helper, failure } => {
            german::helper_failed(helper, helper_failure(*failure))
        }
    }
}

fn image_refusal(refusal: &PreviewImageRefusal) -> String {
    match refusal {
        PreviewImageRefusal::HostNotApproved { host } => german::image_host_not_approved(host),
        PreviewImageRefusal::NotPublic { host } => german::image_not_public(host),
        PreviewImageRefusal::Refused { status } => german::image_refused(status),
        PreviewImageRefusal::Architecture { architecture } => {
            german::image_architecture(architecture)
        }
        other => shown_reason(other),
    }
}

pub(crate) fn machine_refusal(refusal: &MicroVmRefusal) -> String {
    match refusal {
        MicroVmRefusal::ScratchSpaceShort { required_bytes, available_bytes } => {
            german::machine_space_short(
                required_bytes.div_ceil(BYTES_PER_MEGABYTE),
                available_bytes / BYTES_PER_MEGABYTE,
            )
        }
        MicroVmRefusal::ProgramMissing { program } => german::machine_program_missing(program),
        MicroVmRefusal::ProgramDownloadFailed { program, failure } => {
            german::machine_download_failed(program, shown_reason(failure))
        }
        other => shown_reason(other),
    }
}
