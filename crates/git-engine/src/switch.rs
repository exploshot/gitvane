use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;

use git2::{ErrorCode, Oid, Repository, Status, StatusOptions, Tree, Worktree};
use shared_errors::{Error, StashMutationRefusal, SwitchMutationContext, SwitchMutationRefusal};
use shared_types::{
    CheckoutOutcome, CheckoutRequest, StashEntry, StashPopRequest, StashSaveRequest,
    SwitchChangesChoice, SwitchReturnOutcome, SwitchReturnStatus, SwitchWithChangesOutcome,
    SwitchWithChangesRequest,
};

use crate::discard::replaced_by_decomposed_name;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};

const HEAD: &str = "HEAD";
const SWITCH: &str = "switch_with_changes";
const RETURN_PREFIX: &str = "gitvane-switch-return: ";
const STASH_MESSAGE: &str = "GitVane branch switch";
const NO_WORKTREE: &str = "switch needs a working tree";
const NON_UTF8_PATH: &str = "switch path is not valid UTF-8";
const MAIN_WORKTREE: &str = "main";
const MISSING_WORKTREE_NAME: &str = "linked worktree has no name";
const REGULAR_MODE: i32 = 0o100644;
const EXECUTABLE_MODE: i32 = 0o100755;
const INDEX_STAGE: i32 = 0;
const MISSING_DELTA_PATH: &str = "switch change did not identify a path";
const STASH_OID_PREFIX_LEN: usize = 8;

#[derive(Default)]
struct Blockers {
    tracked: Vec<String>,
    untracked: Vec<String>,
    ignored: Vec<String>,
    carry_available: bool,
}

impl Blockers {
    fn is_empty(&self) -> bool {
        self.tracked.is_empty() && self.untracked.is_empty() && self.ignored.is_empty()
    }

    fn refusal(self, before: &(Option<Oid>, Option<String>), target: &str) -> Error {
        refused(
            SwitchMutationRefusal::FilesInTheWay {
                tracked: self.tracked,
                untracked: self.untracked,
                ignored: self.ignored,
                carry_available: self.carry_available,
            },
            before,
            target,
        )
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

    if changed.is_empty() {
        return Ok(Blockers { carry_available: true, ..Blockers::default() });
    }
    let root =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKTREE.to_owned() })?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .disable_pathspec_match(true)
        .update_index(false);
    for path in &changed {
        options.pathspec(path).map_err(|error| git_err(SWITCH, error))?;
        for parent in Path::new(path).ancestors().skip(1) {
            if in_the_way_of_a_directory(&root.join(parent))? {
                options.pathspec(parent).map_err(|error| git_err(SWITCH, error))?;
            }
        }
    }
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(SWITCH, error))?;
    let mut blockers = Blockers::default();
    let mut mergeable = true;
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
                mergeable &=
                    (entry.status() & !(Status::INDEX_MODIFIED | Status::WT_MODIFIED)).is_empty();
                &mut blockers.tracked
            };
            paths.push(path.to_owned());
        }
    }
    for file in replaced_by_decomposed_name(repo, &diff)? {
        let file = String::from_utf8(file)
            .map_err(|error| Error::Validation { reason: format!("{NON_UTF8_PATH}: {error}") })?;
        let ignored =
            repo.status_should_ignore(Path::new(&file)).map_err(|error| git_err(SWITCH, error))?;
        let paths = if ignored { &mut blockers.ignored } else { &mut blockers.untracked };
        if !paths.contains(&file) {
            paths.push(file);
        }
    }
    blockers.carry_available = blockers.untracked.is_empty()
        && blockers.ignored.is_empty()
        && mergeable
        && match &from_tree {
            Some(base) => tracked_carry_available(repo, base, &to_tree, &blockers.tracked)?,
            None => blockers.tracked.is_empty(),
        };
    Ok(blockers)
}

fn in_the_way_of_a_directory(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(!metadata.is_dir()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(Error::Repo {
            operation: SWITCH,
            path: Some(path.to_owned()),
            detail: error.to_string(),
        }),
    }
}

fn tracked_carry_available(
    repo: &Repository,
    base: &Tree<'_>,
    target: &Tree<'_>,
    paths: &[String],
) -> Result<bool, Error> {
    if paths.is_empty() {
        return Ok(true);
    }
    let mut index = repo.index().map_err(|error| git_err(SWITCH, error))?;
    let staged: Vec<_> =
        paths.iter().filter_map(|path| index.get_path(Path::new(path), INDEX_STAGE)).collect();
    if staged.len() != paths.len() {
        return Ok(false);
    }
    index.read_tree(base).map_err(|error| git_err(SWITCH, error))?;
    for entry in &staged {
        index.add(entry).map_err(|error| git_err(SWITCH, error))?;
    }
    let staged = index.write_tree().map_err(|error| git_err(SWITCH, error))?;
    for path in paths {
        let path = Path::new(path);
        let ours = match target.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err(SWITCH, error)),
        };
        let ancestor = match base.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err(SWITCH, error)),
        };
        if !matches!(ancestor.filemode(), REGULAR_MODE | EXECUTABLE_MODE)
            || ancestor.filemode() != ours.filemode()
        {
            return Ok(false);
        }
        index.add_path(path).map_err(|error| git_err(SWITCH, error))?;
        let theirs = index
            .get_path(path, INDEX_STAGE)
            .ok_or_else(|| Error::Validation { reason: MISSING_DELTA_PATH.to_owned() })?;
        if theirs.mode != ancestor.filemode() as u32 {
            return Ok(false);
        }
        for oid in [ancestor.id(), ours.id(), theirs.id] {
            if repo.find_blob(oid).map_err(|error| git_err(SWITCH, error))?.is_binary() {
                return Ok(false);
            }
        }
    }
    let local = index.write_tree().map_err(|error| git_err(SWITCH, error))?;
    for changes in [staged, local] {
        let merged = repo
            .find_tree(changes)
            .and_then(|changes| repo.merge_trees(base, target, &changes, None))
            .map_err(|error| git_err(SWITCH, error))?;
        if merged.has_conflicts() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn return_message(repo: &Repository, branch: &str) -> Result<String, Error> {
    let worktree = if repo.is_worktree() {
        let worktree =
            Worktree::open_from_repository(repo).map_err(|error| git_err(SWITCH, error))?;
        let name = worktree
            .name()
            .map_err(|error| git_err(SWITCH, error))?
            .ok_or_else(|| Error::Validation { reason: MISSING_WORKTREE_NAME.to_owned() })?;
        format!("linked:{name}")
    } else {
        MAIN_WORKTREE.to_owned()
    };
    Ok(format!("{RETURN_PREFIX}{worktree}: {branch}"))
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

pub fn unborn_branch(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.find_reference(HEAD).map_err(|error| git_err(SWITCH, error))?;
    let target = head.symbolic_target().map_err(|error| git_err(SWITCH, error))?;
    Ok(target.and_then(|name| name.strip_prefix(LOCAL_BRANCH_REF_PREFIX)).map(str::to_owned))
}

pub fn resolve_head_state(repo_path: &str) -> Result<(Option<String>, Option<String>), Error> {
    let repo = open_repository(repo_path)?;
    let (oid, branch) = head_state(&repo)?;
    Ok((oid.map(|oid| oid.to_string()), branch))
}

pub fn switch_with_changes(
    repo_path: &str,
    request: &SwitchWithChangesRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<SwitchWithChangesOutcome, Error> {
    let repo = open_repository(repo_path)?;
    crate::checkout::require_clean_operation(&repo)?;
    let before = head_state(&repo)?;
    if crate::agent_worktrees::is_managed_filter_worktree(&repo)? {
        return Err(refused(SwitchMutationRefusal::AgentWorktree, &before, &request.target));
    }
    let expected =
        request.expected_head_oid.as_deref().map(crate::validation::validated_oid).transpose()?;
    if before.0 != expected || before.1 != request.expected_branch {
        return Err(refused(SwitchMutationRefusal::StaleHead, &before, &request.target));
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
        return Err(refused(
            SwitchMutationRefusal::CheckedOutElsewhere {
                branch_name: branch.clone(),
                worktree_path,
            },
            &before,
            &request.target,
        ));
    }
    let blockers = blockers(&repo, before.0, to)?;
    if (!blockers.is_empty() && request.choice == SwitchChangesChoice::Unspecified)
        || (request.choice == SwitchChangesChoice::Carry && !blockers.carry_available)
        || !blockers.ignored.is_empty()
    {
        return Err(blockers.refusal(&before, &request.target));
    }
    if !blockers.untracked.is_empty() && !request.include_untracked {
        return Err(refused(
            SwitchMutationRefusal::UntrackedConsentRequired { paths: blockers.untracked },
            &before,
            &request.target,
        ));
    }
    if request.choice != SwitchChangesChoice::Unspecified
        && let Some(path) = crate::merge_cleanup::first_dirty_submodule(repo_path, environment)?
    {
        return Err(refused(
            SwitchMutationRefusal::SubmoduleChanges { path },
            &before,
            &request.target,
        ));
    }
    let message = if request.choice == SwitchChangesChoice::StashAndReturn {
        let branch = before.1.as_ref().ok_or_else(|| {
            refused(SwitchMutationRefusal::DetachedHead, &before, &request.target)
        })?;
        return_message(&repo, branch)?
    } else {
        STASH_MESSAGE.to_owned()
    };
    drop(repo);
    let stash = if matches!(
        request.choice,
        SwitchChangesChoice::StashAndSwitch | SwitchChangesChoice::StashAndReturn
    ) || (request.choice == SwitchChangesChoice::Carry && !blockers.is_empty())
    {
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
                Some(stash) => stash_failure(stash, error, &before, &request.target),
                None => error,
            },
        )?;
    if request.choice == SwitchChangesChoice::Carry
        && let Some(stash) = &stash
    {
        outcome.switch_return = Some(match restore_stash(repo_path, stash, environment) {
            Ok(restored) => restored,
            Err(error) => SwitchReturnOutcome {
                stash_oid: stash.oid.clone(),
                status: SwitchReturnStatus::Kept,
                detail: Some(error.to_string()),
            },
        });
    }
    if let Some(branch) = &outcome.checkout.branch_name {
        let warning =
            match apply_pending_switch_return(repo_path, branch, stash.as_ref(), environment) {
                Ok(returned) if outcome.switch_return.is_none() => {
                    outcome.switch_return = returned;
                    None
                }
                Ok(Some(returned)) => Some(restore_message(&returned)),
                Ok(None) => None,
                Err(error) => Some(error.to_string()),
            };
        if let Some(detail) = warning {
            let warning = outcome.post_checkout_warning.get_or_insert_with(String::new);
            if !warning.is_empty() {
                warning.push_str("; ");
            }
            warning.push_str(&detail);
        }
    }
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
    Ok(SwitchWithChangesOutcome {
        checkout,
        stash: None,
        switch_return: None,
        post_checkout_warning,
    })
}

fn refused(
    reason: SwitchMutationRefusal,
    before: &(Option<Oid>, Option<String>),
    target: &str,
) -> Error {
    Error::SwitchMutationRefused {
        operation: SWITCH,
        reason,
        context: Box::new(SwitchMutationContext {
            target: target.to_owned(),
            head_oid: before.0.map(|oid| oid.to_string()),
            head_branch: before.1.clone(),
        }),
    }
}

fn stash_failure(
    stash: &StashEntry,
    error: Error,
    before: &(Option<Oid>, Option<String>),
    target: &str,
) -> Error {
    refused(
        SwitchMutationRefusal::StashOperationFailed {
            stash_oid: stash.oid.clone(),
            detail: error.to_string(),
        },
        before,
        target,
    )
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
    match (&outcome.status, &outcome.detail) {
        (SwitchReturnStatus::Kept, detail) => {
            let mut message = format!("stash {} was kept", outcome.stash_oid);
            if let Some(detail) = detail {
                message.push_str(&format!(": {detail}"));
            }
            message
        }
        (_, Some(detail)) => format!(
            "stash {} is already applied; entry could not be removed: {detail}",
            outcome.stash_oid
        ),
        (_, None) => format!("stash {} was applied and removed", outcome.stash_oid),
    }
}

fn apply_pending_switch_return(
    repo_path: &str,
    branch: &str,
    outgoing_stash: Option<&StashEntry>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    let repo = open_repository(repo_path)?;
    let message = format!("On {branch}: {}", return_message(&repo, branch)?);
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
    Ok(Some(match apply() {
        Ok(returned) => returned,
        Err(error) => SwitchReturnOutcome {
            stash_oid: stash.oid.clone(),
            status: SwitchReturnStatus::Kept,
            detail: Some(format!(
                "the changes of stash {} were not restored: {error}",
                stash.oid.chars().take(STASH_OID_PREFIX_LEN).collect::<String>()
            )),
        },
    }))
}
