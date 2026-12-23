use std::collections::BTreeSet;

use git2::{ErrorCode, Oid, Repository, Status, StatusOptions};
use shared_errors::{Error, StashMutationRefusal, SwitchMutationRefusal};
use shared_types::{
    CheckoutOutcome, CheckoutRequest, StashEntry, StashPopRequest, StashSaveRequest,
    SwitchChangesChoice, SwitchReturnOutcome, SwitchReturnStatus, SwitchWithChangesOutcome,
    SwitchWithChangesRequest,
};

use crate::repository::{git_err, open_repository};

const SWITCH: &str = "switch_with_changes";
const RETURN_PREFIX: &str = "gitvane-switch-return: ";
const STASH_MESSAGE: &str = "GitVane branch switch";
const NON_UTF8_PATH: &str = "switch path is not valid UTF-8";
const MISSING_DELTA_PATH: &str = "switch change did not identify a path";

#[derive(Default)]
struct Blockers {
    tracked: Vec<String>,
    untracked: Vec<String>,
    ignored: Vec<String>,
}

impl Blockers {
    fn carry_available(&self) -> bool {
        self.tracked.is_empty() && self.untracked.is_empty() && self.ignored.is_empty()
    }

    fn refusal(self) -> Error {
        let carry_available = self.carry_available();
        refused(SwitchMutationRefusal::FilesInTheWay {
            tracked: self.tracked,
            untracked: self.untracked,
            ignored: self.ignored,
            carry_available,
        })
    }
}

fn blockers(repo: &Repository, from: Option<Oid>, to: Oid) -> Result<Blockers, Error> {
    let tree = |oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(SWITCH, error))
    };
    let from_tree = from.map(tree).transpose()?;
    let to_tree = tree(to)?;
    let diff = repo
        .diff_tree_to_tree(from_tree.as_ref(), Some(&to_tree), None)
        .map_err(|error| git_err(SWITCH, error))?;
    let mut changed = BTreeSet::new();
    for delta in diff.deltas() {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .ok_or_else(|| Error::Validation { reason: MISSING_DELTA_PATH.to_owned() })?;
        changed.insert(
            path.to_str()
                .ok_or_else(|| Error::Validation { reason: NON_UTF8_PATH.to_owned() })?
                .to_owned(),
        );
    }

    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .update_index(false);
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(SWITCH, error))?;
    let mut blockers = Blockers::default();
    for entry in statuses.iter() {
        let path = std::str::from_utf8(entry.path_bytes())
            .map_err(|error| Error::Validation { reason: format!("{NON_UTF8_PATH}: {error}") })?;
        if changed.iter().any(|target| {
            target == path
                || target.starts_with(&format!("{path}/"))
                || path.starts_with(&format!("{target}/"))
        }) {
            let paths = if entry.status().contains(Status::IGNORED) {
                &mut blockers.ignored
            } else if entry.status().contains(Status::WT_NEW) {
                &mut blockers.untracked
            } else {
                &mut blockers.tracked
            };
            paths.push(path.to_owned());
        }
    }
    Ok(blockers)
}

fn head_state(repo: &Repository) -> Result<(Option<Oid>, Option<String>), Error> {
    match repo.head() {
        Ok(head) => Ok((
            Some(head.peel_to_commit().map_err(|error| git_err(SWITCH, error))?.id()),
            if head.is_branch() {
                Some(head.shorthand().map_err(|error| git_err(SWITCH, error))?.to_owned())
            } else {
                None
            },
        )),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
            Ok((None, None))
        }
        Err(error) => Err(git_err(SWITCH, error)),
    }
}

pub fn switch_with_changes(
    repo_path: &str,
    request: &SwitchWithChangesRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<SwitchWithChangesOutcome, Error> {
    let repo = open_repository(repo_path)?;
    crate::checkout::require_clean_operation(&repo)?;
    if crate::agent_worktrees::is_managed_filter_worktree(&repo)? {
        return Err(refused(SwitchMutationRefusal::AgentWorktree));
    }
    let before = head_state(&repo)?;
    let expected =
        request.expected_head_oid.as_deref().map(crate::validation::validated_oid).transpose()?;
    if before.0 != expected {
        return Err(refused(SwitchMutationRefusal::StaleHead));
    }
    let (to, target_branch) = match crate::checkout::resolve_branch(&repo, &request.target)? {
        Some((branch, remote)) => (
            branch.get().peel_to_commit().map_err(|error| git_err(SWITCH, error))?.id(),
            Some(crate::checkout::resolved_branch_name(&branch, &remote)?),
        ),
        None => (
            crate::validation::validated_oid(&crate::revision::resolve_revision(
                repo_path,
                &request.target,
            )?)?,
            None,
        ),
    };
    if let Some(branch) = &target_branch
        && let Some(worktree_path) =
            crate::checkout::other_worktree_for_branch(&repo, repo_path, branch)?
    {
        return Err(refused(SwitchMutationRefusal::CheckedOutElsewhere {
            branch_name: branch.clone(),
            worktree_path,
        }));
    }
    let blockers = blockers(&repo, before.0, to)?;
    if (!blockers.carry_available() && request.choice == SwitchChangesChoice::Unspecified)
        || !blockers.ignored.is_empty()
    {
        return Err(blockers.refusal());
    }
    if !blockers.untracked.is_empty() && !request.include_untracked {
        return Err(refused(SwitchMutationRefusal::UntrackedConsentRequired {
            paths: blockers.untracked,
        }));
    }
    if request.choice == SwitchChangesChoice::Carry && !blockers.carry_available() {
        return Err(blockers.refusal());
    }
    if request.choice != SwitchChangesChoice::Unspecified
        && let Some(path) = crate::merge_cleanup::first_dirty_submodule(repo_path, environment)?
    {
        return Err(refused(SwitchMutationRefusal::SubmoduleChanges { path }));
    }
    let message = if request.choice == SwitchChangesChoice::StashAndReturn {
        let branch =
            before.1.as_ref().ok_or_else(|| refused(SwitchMutationRefusal::DetachedHead))?;
        format!("{RETURN_PREFIX}{branch}")
    } else {
        STASH_MESSAGE.to_owned()
    };
    drop(repo);
    let stash = if matches!(
        request.choice,
        SwitchChangesChoice::StashAndSwitch | SwitchChangesChoice::StashAndReturn
    ) {
        match crate::stash::save_stash(
            repo_path,
            &StashSaveRequest {
                message: Some(message),
                include_untracked: !blockers.untracked.is_empty(),
                keep_index: false,
            },
        ) {
            Ok(stash) => Some(stash),
            Err(Error::StashMutationRefused {
                reason: StashMutationRefusal::NoLocalChanges,
                ..
            }) => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let mut outcome =
        perform_switch(repo_path, &request.target, &before, stash.as_ref(), environment).map_err(
            |error| match &stash {
                Some(stash) => stash_failure(stash, error),
                None => error,
            },
        )?;
    outcome.stash = stash;
    Ok(outcome)
}

fn perform_switch(
    repo_path: &str,
    target: &str,
    before: &(Option<Oid>, Option<String>),
    stash: Option<&StashEntry>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<SwitchWithChangesOutcome, Error> {
    let (checkout, post_checkout_warning) = match crate::checkout::checkout_branch(
        repo_path,
        &CheckoutRequest { target: target.to_owned() },
        environment,
    ) {
        Ok(outcome) => (outcome, None),
        Err(error) => {
            let repo = open_repository(repo_path)?;
            let after = head_state(&repo)?;
            if after == *before {
                return Err(match stash {
                    Some(stash) => Error::Git {
                        operation: SWITCH,
                        detail: match restore_stash(repo_path, stash, environment) {
                            Ok(restored) => format!(
                                "{error}; changes were put back; {}",
                                restore_message(&restored)
                            ),
                            Err(restore_error) => {
                                format!("{error}; putting changes back failed: {restore_error}")
                            }
                        },
                    },
                    None => error,
                });
            }
            (
                CheckoutOutcome {
                    head_oid: after.0.map(|oid| oid.to_string()),
                    branch_name: after.1,
                    refusal_reason: None,
                },
                Some(error.to_string()),
            )
        }
    };
    let mut outcome = SwitchWithChangesOutcome {
        checkout,
        stash: None,
        switch_return: None,
        post_checkout_warning,
    };
    if let Some(branch) = &outcome.checkout.branch_name {
        match apply_pending_switch_return(repo_path, branch, stash, environment) {
            Ok(returned) => outcome.switch_return = returned,
            Err(error) => {
                let warning = outcome.post_checkout_warning.get_or_insert_with(String::new);
                if !warning.is_empty() {
                    warning.push_str("; ");
                }
                warning.push_str(&error.to_string());
            }
        }
    }
    Ok(outcome)
}

fn refused(reason: SwitchMutationRefusal) -> Error {
    Error::SwitchMutationRefused { operation: SWITCH, reason }
}

fn stash_failure(stash: &StashEntry, error: Error) -> Error {
    refused(SwitchMutationRefusal::StashOperationFailed {
        stash_oid: stash.oid.clone(),
        detail: error.to_string(),
    })
}

fn restore_stash(
    repo_path: &str,
    stash: &StashEntry,
    environment: crate::GitEnvironmentPolicy,
) -> Result<SwitchReturnOutcome, Error> {
    let removal = crate::stash::pop_stash_reporting_removal(
        repo_path,
        &StashPopRequest { index: stash.index, oid: stash.oid.clone(), reinstate_index: true },
        environment,
    )?;
    let (status, detail) = match removal {
        Ok(()) => (SwitchReturnStatus::Applied, None),
        Err(error) => (SwitchReturnStatus::AppliedEntryKept, Some(error.to_string())),
    };
    Ok(SwitchReturnOutcome { stash_oid: stash.oid.clone(), status, detail })
}

fn restore_message(outcome: &SwitchReturnOutcome) -> String {
    match &outcome.detail {
        Some(detail) => format!(
            "stash {} is already applied; entry could not be removed: {detail}",
            outcome.stash_oid
        ),
        None => format!("stash {} was applied and removed", outcome.stash_oid),
    }
}

fn apply_pending_switch_return(
    repo_path: &str,
    branch: &str,
    outgoing_stash: Option<&StashEntry>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    let message = format!("On {branch}: {RETURN_PREFIX}{branch}");
    let stash = crate::stash::list_stashes(repo_path)?
        .entries
        .into_iter()
        .filter(|entry| entry.message == message)
        .min_by_key(|entry| entry.index);
    let Some(stash) = stash else {
        return Ok(None);
    };
    if outgoing_stash.is_some_and(|outgoing| outgoing.oid == stash.oid) {
        return Ok(None);
    }
    let apply = || {
        let repo = open_repository(repo_path)?;
        let tip = repo
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| git_err(SWITCH, error))?
            .id();
        let base = crate::validation::validated_oid(&stash.parent_oid)?;
        if tip != base
            && !repo.graph_descendant_of(tip, base).map_err(|error| git_err(SWITCH, error))?
        {
            return Ok(SwitchReturnOutcome {
                stash_oid: stash.oid.clone(),
                status: SwitchReturnStatus::Kept,
                detail: None,
            });
        }
        restore_stash(repo_path, &stash, environment)
    };
    apply().map(Some).map_err(|error| stash_failure(&stash, error))
}
