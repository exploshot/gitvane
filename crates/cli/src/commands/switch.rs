use crate::commands::branch::PARTIAL_CREATE_ACTIONS;
use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args};
use shared_errors::Error;
use shared_types::{BranchCreateRequest, SwitchChangesChoice, SwitchWithChangesRequest};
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
    let created = match start_point {
        Some(start_point) => {
            let request = BranchCreateRequest { branch_name: revision.clone(), start_point };
            let result = target.mutate(MutationOperation::CreateBranch { request }).await?;
            expect_mutation!(&result, CreateBranch(()), COMMAND);
            Some((revision.clone(), result))
        }
        None => None,
    };
    let switched = switch_to(target, revision, choice, args.include_untracked).await;
    match (switched, created) {
        (Err(failure), Some((name, result))) => {
            let output = Output::new(COMMAND, &result, views::branch_created(&name, false))?;
            Ok(output.with_partial_failure(Failure::PartialActions {
                source: Box::new(failure),
                actions: format!("{PARTIAL_CREATE_ACTIONS}: {}", views::sanitize(&name)),
            }))
        }
        (switched, _) => switched,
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
