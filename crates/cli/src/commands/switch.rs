use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args};
use shared_errors::Error;
use shared_types::{
    DirtySwitchAnalysisRequest, DirtySwitchBlockers, SwitchChangesChoice, SwitchWithChangesRequest,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "switch";
const REVISION_HELP: &str = "Branch or revision to switch to";
const STASH_HELP: &str = "Stash local changes, switch, then leave them stashed";
const CARRY_HELP: &str = "Carry local changes onto the target branch";
const RETURN_HELP: &str = "Stash local changes, switch, and bring them back on returning";
const INCLUDE_UNTRACKED_HELP: &str = "Also stash untracked files that would be overwritten";
const CARRY_SUGGESTION: &str = "pass --carry to bring them along, --stash to stash them, \
    or --return to stash and bring them back when you return";
const STASH_ONLY_SUGGESTION: &str = "pass --stash to stash them, \
    or --return to stash and bring them back when you return";
const INCLUDE_UNTRACKED_SUGGESTION: &str =
    "; pass --include-untracked to also stash the untracked files";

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
    match requested_choice(&args) {
        Some(choice) => with_changes(target, args.revision, choice, args.include_untracked).await,
        None => {
            preflight(target, &args.revision).await?;
            with_changes(target, args.revision, SwitchChangesChoice::Carry, args.include_untracked)
                .await
        }
    }
}

fn requested_choice(args: &SwitchArgs) -> Option<SwitchChangesChoice> {
    if args.carry {
        Some(SwitchChangesChoice::Carry)
    } else if args.stash_and_return {
        Some(SwitchChangesChoice::StashAndReturn)
    } else if args.stash {
        Some(SwitchChangesChoice::StashAndSwitch)
    } else {
        None
    }
}

// see NGG-4366: a plain `gv switch` names the blocking files and only
// suggests flags that could actually succeed, instead of a generic refusal.
async fn preflight(target: &Target, revision: &str) -> Result<(), Failure> {
    let request = DirtySwitchAnalysisRequest { target: revision.to_owned() };
    let analyzed = target.read(ReadOperation::AnalyzeDirtySwitch { request }).await?;
    expect_read!(analyzed, AnalyzeDirtySwitch(blockers), COMMAND);
    let Some(blockers) = blockers else {
        return Ok(());
    };
    Err(Error::Validation { reason: dirty_worktree_message(&blockers) }.into())
}

fn dirty_worktree_message(blockers: &DirtySwitchBlockers) -> String {
    let mut paths: Vec<&str> = blockers
        .blocking_tracked_paths
        .iter()
        .chain(blockers.overwritten_untracked_paths.iter())
        .map(String::as_str)
        .collect();
    paths.sort_unstable();
    let mut message = format!("local changes are in the way: {}; ", paths.join(", "));
    message.push_str(if blockers.carry_available {
        CARRY_SUGGESTION
    } else {
        STASH_ONLY_SUGGESTION
    });
    if !blockers.overwritten_untracked_paths.is_empty() {
        message.push_str(INCLUDE_UNTRACKED_SUGGESTION);
    }
    message
}

async fn with_changes(
    target: &Target,
    revision: String,
    choice: SwitchChangesChoice,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let head_result = target.read(ReadOperation::ResolveHeadCommit {}).await?;
    expect_read!(head_result, ResolveHeadCommit(expected_head_oid), COMMAND);
    let request =
        SwitchWithChangesRequest { target: revision, choice, include_untracked, expected_head_oid };
    let result = target.mutate(MutationOperation::SwitchWithChanges { request }).await?;
    expect_mutation!(&result, SwitchWithChanges(outcome), COMMAND);
    Output::new(COMMAND, &result, views::switch(outcome))
}
