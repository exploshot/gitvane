use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args};
use shared_types::{SwitchChangesChoice, SwitchWithChangesRequest};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "switch";
const REVISION_HELP: &str = "Branch or revision to switch to";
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
pub struct SwitchArgs {
    #[arg(help = REVISION_HELP, value_parser = crate::parse_text)]
    pub revision: String,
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
    let head_result = target.read(ReadOperation::ResolveHeadCommit {}).await?;
    expect_read!(head_result, ResolveHeadCommit(expected_head_oid), COMMAND);
    let branches_result = target.read(ReadOperation::Branches {}).await?;
    expect_read!(branches_result, Branches(branches), COMMAND);
    let expected_branch =
        branches.into_iter().find(|branch| branch.is_head).map(|branch| branch.name);
    let request = SwitchWithChangesRequest {
        target: args.revision,
        choice,
        include_untracked: args.include_untracked,
        expected_head_oid,
        expected_branch,
    };
    let result = target.mutate(MutationOperation::SwitchWithChanges { request }).await?;
    expect_mutation!(&result, SwitchWithChanges(outcome), COMMAND);
    Output::new(COMMAND, &result, views::switch(outcome))
}
