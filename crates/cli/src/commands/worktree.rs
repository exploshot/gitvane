use crate::copy;
use crate::reply::{Failure, Output, expect_mutation, expect_read, result_mismatch};
use crate::target::{REPOSITORY_PATH_NOT_UTF8, Target};
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::{WorktreeLockRequest, WorktreeRemoveWithBranchRequest};
use std::path::Path;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::worktree_overview::summarize_worktrees;

const LIST_ABOUT: &str = "List worktrees";
const ADD_ABOUT: &str = "Add a linked worktree or a Jujutsu workspace";
const ADD_DETACHED_ABOUT: &str = "Add a detached worktree at a commit";
const ADD_PATH_HELP: &str = "Directory for the new worktree";
const REMOVE_ABOUT: &str = "Remove a linked worktree";
const REMOVE_REGISTRATION_ABOUT: &str =
    "Remove an inaccessible worktree registration, or forget a Jujutsu workspace";
const PRUNE_ABOUT: &str = "Prune missing worktrees and recover recorded removals";
const LOCK_ABOUT: &str = "Lock a worktree against removal";
const UNLOCK_ABOUT: &str = "Unlock a worktree";

const LIST_COMMAND: &str = "worktree.list";
const LIST_STATUS_COMMAND: &str = "worktree.list.status";
const ADD_COMMAND: &str = "worktree.add";
const ADD_DETACHED_COMMAND: &str = "worktree.add-detached";
const REMOVE_COMMAND: &str = "worktree.remove";
const REMOVE_REGISTRATION_COMMAND: &str = "worktree.remove-registration";
const PRUNE_COMMAND: &str = "worktree.prune";
const PRUNE_INVOCATION: [&str; 2] = ["worktree", "prune"];
const LOCK_COMMAND: &str = "worktree.lock";
const UNLOCK_COMMAND: &str = "worktree.unlock";

const PATH_HAS_NO_NAME: &str = "worktree path has no final path component to derive a name from";
const NO_BRANCH_TO_REMOVE: &str = "worktree has no branch recorded to remove alongside it";
const DEFAULT_START: &str = "HEAD";
const UNEXPECTED_START: &str = "a worktree start point requires a new branch";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum WorktreeCommand {
    #[command(about = LIST_ABOUT)]
    List {
        #[arg(help = "Include dirty state, upstream divergence and agent occupancy", long)]
        status: bool,
    },
    #[command(about = ADD_ABOUT)]
    Add {
        #[arg(help = ADD_PATH_HELP, value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Existing branch to check out", long, value_parser = crate::parse_text)]
        branch: Option<String>,
        #[arg(help = "Create and check out a new branch", short = 'b', value_parser = crate::parse_text, conflicts_with = "branch")]
        new_branch: Option<String>,
        #[arg(help = "Create or reset a branch to the start point and check it out", short = 'B', value_parser = crate::parse_text, conflicts_with_all = ["branch", "new_branch"])]
        reset_branch: Option<String>,
        #[arg(help = "Check out revision without -b, or start a new branch with -b", value_parser = crate::parse_text)]
        start: Option<String>,
        #[arg(help = "Administrative name of the new worktree", long, value_parser = crate::parse_text)]
        name: Option<String>,
    },
    #[command(about = ADD_DETACHED_ABOUT)]
    AddDetached {
        #[arg(help = ADD_PATH_HELP, value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Full commit OID to check out", value_parser = crate::parse_text)]
        commit_oid: String,
        #[arg(help = "Administrative name of the new worktree", long, value_parser = crate::parse_text)]
        name: String,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(help = "Worktree directory to remove", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Also delete the worktree branch", long)]
        with_branch: bool,
        #[arg(long, help = "Remove even when local changes cannot be backed up")]
        confirm_without_backup: bool,
        #[arg(help = "Force removal; repeat for a locked worktree", short = 'f', long, action = clap::ArgAction::Count)]
        force: u8,
    },
    #[command(about = REMOVE_REGISTRATION_ABOUT)]
    RemoveRegistration {
        #[arg(help = "Inaccessible worktree directory to unregister", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = PRUNE_ABOUT)]
    Prune {
        #[arg(long, help = "Abandon a merge cleanup journal, keeping its recovery copies", value_parser = crate::parse_text)]
        abandon_cleanup: Option<String>,
    },
    #[command(about = LOCK_ABOUT)]
    Lock {
        #[arg(help = "Worktree directory to lock", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Reason for the lock", long, value_parser = crate::parse_text)]
        reason: Option<String>,
    },
    #[command(about = UNLOCK_ABOUT)]
    Unlock {
        #[arg(help = "Worktree directory to unlock", value_parser = crate::parse_text)]
        path: String,
    },
}

pub async fn run(
    command: WorktreeCommand,
    target: &Target,
    placement: engine_git::WorktreePlacement,
) -> Result<Output, Failure> {
    match command {
        WorktreeCommand::List { status: false } => list(target).await,
        WorktreeCommand::List { status: true } => list_status(target).await,
        WorktreeCommand::Add { path, branch, new_branch, reset_branch, start, name } => {
            let new_branch = match (new_branch, reset_branch) {
                (Some(branch_name), _) => Some(NewBranch { branch_name, force: false }),
                (None, Some(branch_name)) => Some(NewBranch { branch_name, force: true }),
                (None, None) => None,
            };
            add(target, path, branch, new_branch, start, name, placement).await
        }
        WorktreeCommand::AddDetached { path, commit_oid, name } => {
            add_detached(target, path, commit_oid, name, placement).await
        }
        WorktreeCommand::Remove { path, with_branch, force, confirm_without_backup } => {
            remove(target, path, with_branch, force, confirm_without_backup).await
        }
        WorktreeCommand::RemoveRegistration { path } => remove_registration(target, path).await,
        WorktreeCommand::Prune { abandon_cleanup } => prune(target, abandon_cleanup).await,
        WorktreeCommand::Lock { path, reason } => lock(target, path, reason).await,
        WorktreeCommand::Unlock { path } => unlock(target, path).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Worktrees {}).await?;
    expect_read!(&result, Worktrees(worktrees), LIST_COMMAND);
    Output::new(LIST_COMMAND, &result, views::worktrees(worktrees))
}

async fn list_status(target: &Target) -> Result<Output, Failure> {
    let worktrees = target.read(ReadOperation::Worktrees {}).await?.into_list_worktrees()?;
    let paths: Vec<String> = worktrees.iter().map(|worktree| worktree.path.clone()).collect();
    let mut states = Vec::with_capacity(paths.len());
    for chunk in paths.chunks(engine_git::MAX_WORKTREE_STATE_PATHS) {
        let read = ReadOperation::WorktreeStates { paths: chunk.to_vec() };
        states.extend(target.read(read).await?.into_get_worktree_states()?);
    }
    let branches = target.read(ReadOperation::BranchRefs {}).await?.into_branches()?;
    let leases = target.repository_leases().await?;
    let overview = summarize_worktrees(worktrees, states, &branches, leases);
    Output::new(LIST_STATUS_COMMAND, &overview, views::worktree_overview(&overview))
}

struct NewBranch {
    branch_name: String,
    force: bool,
}

async fn add(
    target: &Target,
    path: String,
    branch: Option<String>,
    new_branch: Option<NewBranch>,
    start: Option<String>,
    name: Option<String>,
    placement: engine_git::WorktreePlacement,
) -> Result<Output, Failure> {
    let name = match name {
        Some(name) => name,
        None => derive_name(&path)?,
    };
    if new_branch.is_none() && branch.is_some() && start.is_some() {
        return Err(Error::Validation { reason: UNEXPECTED_START.to_owned() }.into());
    }
    let git_worktrees = match target {
        Target::Local(local) if workspace_runtime::jujutsu::colocated(local.path())?.is_none() => {
            Some(local)
        }
        _ => None,
    };
    let names_nothing = new_branch.is_none() && branch.is_none();
    let jujutsu = match target {
        Target::Local(_) => git_worktrees.is_none(),
        Target::Remote(_) if names_nothing && start.is_none() => {
            target.read(ReadOperation::Status {}).await?.into_status()?.jujutsu
        }
        Target::Remote(_) => false,
    };
    let at_revision = names_nothing && (start.is_some() || jujutsu);
    let start = match start {
        Some(start) => start,
        None => DEFAULT_START.to_owned(),
    };
    let force_branch = new_branch.as_ref().is_some_and(|new_branch| new_branch.force);
    let new_branch_name = new_branch.as_ref().map(|new_branch| new_branch.branch_name.clone());
    let branch_name = match branch.or(new_branch_name) {
        Some(branch) => branch,
        None => name.clone(),
    };
    let path = match placement {
        engine_git::WorktreePlacement::UserChosenPath
        | engine_git::WorktreePlacement::OutsideRepository => {
            target.worktree_path_argument(&path)?
        }
        engine_git::WorktreePlacement::ContainedInRepository => path,
    };
    let result = match git_worktrees {
        Some(local) => {
            local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, _context| {
                    let repo_path = canonical.to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    if new_branch.is_some() {
                        engine_git::add_worktree_from_start_with_placement(
                            repo_path,
                            &name,
                            &path,
                            &branch_name,
                            engine_git::BranchStart { start_point: &start, force: force_branch },
                            placement,
                            engine_git::GitEnvironmentPolicy::HonourCaller,
                        )
                        .map(MutationResult::AddWorktreeFromStart)
                    } else if at_revision {
                        engine_git::add_worktree_at_revision_with_placement(
                            repo_path,
                            &name,
                            &path,
                            &start,
                            placement,
                            engine_git::GitEnvironmentPolicy::HonourCaller,
                        )
                        .map(MutationResult::AddWorktreeAtRevision)
                    } else {
                        engine_git::add_worktree_with_placement(
                            repo_path,
                            &name,
                            &path,
                            &branch_name,
                            placement,
                            engine_git::GitEnvironmentPolicy::HonourCaller,
                        )
                        .map(MutationResult::AddWorktree)
                    }
                })
                .await?
        }
        None => {
            let operation = if new_branch.is_some() {
                MutationOperation::AddWorktreeFromStart {
                    name,
                    worktree_path: path,
                    branch_name,
                    start_point: start,
                    force_branch,
                    placement,
                }
            } else if at_revision {
                MutationOperation::AddWorktreeAtRevision {
                    name,
                    worktree_path: path,
                    start_point: start,
                    placement,
                }
            } else {
                MutationOperation::AddWorktree { name, worktree_path: path, branch_name, placement }
            };
            target.mutate(operation).await?
        }
    };
    let state = match &result {
        MutationResult::AddWorktree(state)
        | MutationResult::AddWorktreeFromStart(state)
        | MutationResult::AddWorktreeAtRevision(state) => state,
        _ => return Err(result_mismatch(ADD_COMMAND)),
    };
    Output::new(ADD_COMMAND, &result, views::worktree_state(state))
}

async fn add_detached(
    target: &Target,
    path: String,
    commit_oid: String,
    name: String,
    placement: engine_git::WorktreePlacement,
) -> Result<Output, Failure> {
    let result = target
        .mutate(MutationOperation::AddDetachedWorktree {
            name,
            worktree_path: path,
            commit_oid,
            placement,
        })
        .await?;
    expect_mutation!(&result, AddDetachedWorktree(state), ADD_DETACHED_COMMAND);
    Output::new(ADD_DETACHED_COMMAND, &result, views::worktree_state(state))
}

async fn remove(
    target: &Target,
    path: String,
    with_branch: bool,
    force: u8,
    confirm_without_backup: bool,
) -> Result<Output, Failure> {
    let worktree_path = target.worktree_path_argument(&path)?;
    if !with_branch {
        let result = target
            .mutate(MutationOperation::RemoveWorktree {
                confirm_without_backup,
                confirmed_unsaved_paths: Vec::new(),
                worktree_path,
                force,
            })
            .await
            .map_err(|err| echo_worktree_argument(err, &path))?;
        expect_mutation!(&result, RemoveWorktree(state), REMOVE_COMMAND);
        let line = copy::common_removed_worktree(views::sanitize(&state.worktree.path));
        let mut human = format!("{line}\n");
        human.push_str(&views::merge_cleanup_recovery(&state.cleanup_recovery));
        return Output::new(REMOVE_COMMAND, &result, human);
    }

    let branch_name = branch_name_at(target, &worktree_path).await?;
    let request =
        WorktreeRemoveWithBranchRequest { worktree_path, branch_name: branch_name.clone() };
    let result = target
        .mutate(MutationOperation::RemoveWorktreeWithBranch {
            confirm_without_backup,
            confirmed_unsaved_paths: Vec::new(),
            request,
            force,
        })
        .await
        .map_err(|err| echo_worktree_argument(err, &path))?;
    expect_mutation!(&result, RemoveWorktreeWithBranch(state), REMOVE_COMMAND);
    let line = copy::worktree_removed_with_branch(
        views::sanitize(&state.worktree.path),
        views::sanitize(&branch_name),
    );
    let mut human = format!("{line}\n");
    human.push_str(&views::merge_cleanup_recovery(&state.cleanup_recovery));
    Output::new(REMOVE_COMMAND, &result, human)
}

async fn remove_registration(target: &Target, path: String) -> Result<Output, Failure> {
    let worktree_path = target.worktree_path_argument(&path)?;
    let result = target
        .mutate(MutationOperation::RemoveWorktreeRegistration { worktree_path })
        .await
        .map_err(|err| echo_worktree_argument(err, &path))?;
    expect_mutation!(&result, RemoveWorktree(state), REMOVE_REGISTRATION_COMMAND);
    let line = copy::worktree_registration_removed(views::sanitize(&state.worktree.path));
    let human = format!("{line}\n");
    Output::new(REMOVE_REGISTRATION_COMMAND, &result, human)
}

fn echo_worktree_argument(failure: Failure, argument: &str) -> Failure {
    match failure {
        Failure::Local(Error::WorktreeNotAWorkingTree { .. }) => {
            Failure::Local(Error::WorktreeNotAWorkingTree { worktree_path: argument.to_owned() })
        }
        other => other,
    }
}

async fn prune(target: &Target, abandon_cleanup: Option<String>) -> Result<Output, Failure> {
    let abandon_cleanup = abandon_cleanup.map(std::path::PathBuf::from);
    let result = target.mutate(MutationOperation::PruneWorktrees { abandon_cleanup }).await?;
    expect_mutation!(&result, PruneWorktrees(pruned), PRUNE_COMMAND);
    let mut human = views::worktrees(&pruned.pruned_registrations);
    for outcome in &pruned.staged_path_outcomes {
        let path = views::sanitize(&outcome.path);
        let line = match outcome.status {
            engine_git::StagedPathStatus::Completed => copy::worktree_staged_completed(path),
            engine_git::StagedPathStatus::RequiresAttention => {
                copy::worktree_staging_attention(path)
            }
        };
        human.push_str(&format!("{line}\n"));
    }
    human.push_str(&views::merge_cleanup_recovery_hinting(
        &pruned.cleanup_recovery,
        &PRUNE_INVOCATION,
    ));
    Output::new(PRUNE_COMMAND, &result, human)
}

async fn lock(target: &Target, path: String, reason: Option<String>) -> Result<Output, Failure> {
    let worktree_path = target.worktree_path_argument(&path)?;
    let request = WorktreeLockRequest { worktree_path, locked: true, reason };
    let result = target.mutate(MutationOperation::WorktreeLock { request }).await?;
    expect_mutation!(&result, WorktreeLock(state), LOCK_COMMAND);
    Output::new(LOCK_COMMAND, &result, views::worktree_state(state))
}

async fn unlock(target: &Target, path: String) -> Result<Output, Failure> {
    let worktree_path = target.worktree_path_argument(&path)?;
    let request = WorktreeLockRequest { worktree_path, locked: false, reason: None };
    let result = target.mutate(MutationOperation::WorktreeLock { request }).await?;
    expect_mutation!(&result, WorktreeLock(state), UNLOCK_COMMAND);
    Output::new(UNLOCK_COMMAND, &result, views::worktree_state(state))
}

fn derive_name(path: &str) -> Result<String, Failure> {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: PATH_HAS_NO_NAME.to_owned() }.into())
}

async fn branch_name_at(target: &Target, path: &str) -> Result<String, Failure> {
    let result =
        target.read(ReadOperation::WorktreeState { worktree_path: path.to_owned() }).await?;
    expect_read!(&result, WorktreeState(state), REMOVE_COMMAND);
    state
        .worktree
        .branch_name
        .clone()
        .ok_or_else(|| Error::Validation { reason: NO_BRANCH_TO_REMOVE.to_owned() }.into())
}
