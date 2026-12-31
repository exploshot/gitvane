use crate::commands::branch::PARTIAL_CREATE_ACTIONS;
use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args};
use shared_errors::Error;
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, BranchUpstreamRequest, RefKind, SwitchChangesChoice,
    SwitchWithChangesRequest,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "switch";
const REVISION_HELP: &str = "Branch or revision to switch to; with --create, the start point";
const CREATE_HELP: &str = "Create this branch, then switch to it";
const DEFAULT_START: &str = "HEAD";
const TARGET_REQUIRED: &str = "switch needs a branch, a revision or --create";
const STASH_HELP: &str = "Stash local changes, switch, then leave them stashed";
const CARRY_HELP: &str = "Carry local changes onto the target branch";
const RETURN_HELP: &str = "Stash local changes, switch, and bring them back on returning";
const INCLUDE_UNTRACKED_HELP: &str =
    "Agree to stash all untracked files if any would be overwritten";

#[derive(Debug, Args, PartialEq, Eq)]
#[command(group(
    ArgGroup::new("switch_mode")
        .required(false)
        .multiple(false)
        .args(["stash", "carry", "stash_and_return"])
))]
#[command(group(
    ArgGroup::new("switch_target")
        .required(true)
        .multiple(true)
        .args(["revision", "create"])
))]
pub struct SwitchArgs {
    #[arg(help = REVISION_HELP, value_parser = crate::parse_text)]
    pub revision: Option<String>,
    #[arg(short = 'c', long, value_name = "NAME", help = CREATE_HELP, value_parser = crate::parse_text)]
    pub create: Option<String>,
    #[arg(long, help = STASH_HELP)]
    pub stash: bool,
    #[arg(long, help = CARRY_HELP)]
    pub carry: bool,
    #[arg(long = "return", help = RETURN_HELP)]
    pub stash_and_return: bool,
    #[arg(long, help = INCLUDE_UNTRACKED_HELP)]
    pub include_untracked: bool,
}

pub async fn run(target: &Target, args: SwitchArgs) -> Result<Output, Failure> {
    let choice = if args.carry {
        SwitchChangesChoice::Carry
    } else if args.stash_and_return {
        SwitchChangesChoice::StashAndReturn
    } else if args.stash {
        SwitchChangesChoice::StashAndSwitch
    } else {
        SwitchChangesChoice::Unspecified
    };
    let (revision, start_point) = match (args.create, args.revision) {
        (Some(name), Some(start)) => (name, Some(start)),
        (Some(name), None) => (name, Some(DEFAULT_START.to_owned())),
        (None, Some(revision)) => (revision, None),
        (None, None) => {
            return Err(Error::Validation { reason: TARGET_REQUIRED.to_owned() }.into());
        }
    };
    let Some(start_point) = start_point else {
        return switch_to(target, revision, choice, args.include_untracked).await;
    };
    create_and_switch(target, revision, start_point, choice, args.include_untracked).await
}

async fn create_and_switch(
    target: &Target,
    name: String,
    start_point: String,
    choice: SwitchChangesChoice,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let start_oid = resolve_revision(target, COMMAND, &start_point).await?;
    let upstream = remote_branch(target, &start_point).await?;
    let request = BranchCreateRequest { branch_name: name.clone(), start_point };
    let created = target.mutate(MutationOperation::CreateBranch { request }).await?;
    expect_mutation!(&created, CreateBranch(()), COMMAND);
    match switch_to(target, name.clone(), choice, include_untracked).await {
        Ok(output) => match upstream {
            Some(upstream_ref) => track(target, name, upstream_ref, output).await,
            None => Ok(output),
        },
        Err(refusal) => {
            let request = BranchDeleteRequest {
                branch_name: name.clone(),
                force: true,
                expected_tip_oid: Some(start_oid),
            };
            match target.mutate(MutationOperation::DeleteBranch { request }).await {
                Ok(_) => Err(refusal),
                Err(_) => {
                    let text = views::branch_created(&name, false);
                    let output = Output::new(COMMAND, &created, text)?;
                    Ok(output.with_partial_failure(partial(&name, refusal)))
                }
            }
        }
    }
}

async fn remote_branch(target: &Target, start_point: &str) -> Result<Option<String>, Failure> {
    let result = target.read(ReadOperation::BranchRefs {}).await?;
    expect_read!(result, Branches(branches), COMMAND);
    let local = branches
        .iter()
        .any(|branch| branch.kind == RefKind::LocalBranch && branch.name == start_point);
    Ok(branches
        .into_iter()
        .find(|branch| {
            !local
                && branch.kind == RefKind::RemoteBranch
                && (branch.name == start_point || branch.full_name == start_point)
        })
        .map(|branch| branch.full_name))
}

async fn track(
    target: &Target,
    name: String,
    upstream_ref: String,
    output: Output,
) -> Result<Output, Failure> {
    let request =
        BranchUpstreamRequest { branch_name: name.clone(), upstream_ref, automatic: true };
    match target.mutate(MutationOperation::SetBranchUpstream { request }).await {
        Ok(_) => Ok(output),
        Err(failure) => Ok(output.with_partial_failure(partial(&name, failure))),
    }
}

fn partial(name: &str, failure: Failure) -> Failure {
    Failure::PartialActions {
        source: Box::new(failure),
        actions: format!("{PARTIAL_CREATE_ACTIONS}: {}", views::sanitize(name)),
    }
}

async fn switch_to(
    target: &Target,
    revision: String,
    choice: SwitchChangesChoice,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let head_result = target.read(ReadOperation::ResolveHeadState {}).await?;
    expect_read!(head_result, ResolveHeadState(head), COMMAND);
    let (expected_head_oid, expected_branch) = head;
    let request = SwitchWithChangesRequest {
        target: revision,
        choice,
        include_untracked,
        expected_head_oid,
        expected_branch,
    };
    let result = target.mutate(MutationOperation::SwitchWithChanges { request }).await?;
    expect_mutation!(&result, SwitchWithChanges(outcome), COMMAND);
    Output::new(COMMAND, &result, views::switch(outcome))
}
