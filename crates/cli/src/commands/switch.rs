use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args};
use shared_errors::Error;
use shared_types::{
    CheckoutRequest, DirtySwitchAnalysisRequest, DirtySwitchKind, SwitchChangesChoice,
    SwitchWithChangesRequest,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "switch";
const REVISION_HELP: &str = "Branch or revision to switch to";
const STASH_HELP: &str = "Stash local changes, switch, then leave them stashed";
const CARRY_HELP: &str = "Carry local changes onto the target branch";
const INCLUDE_UNTRACKED_HELP: &str = "Also stash untracked files that would be overwritten";
const DIRTY_WORKTREE: &str = "local changes are in the way; pass --carry to bring them along \
    or --stash to stash them first";

#[derive(Debug, Args, PartialEq, Eq)]
#[command(group(
    ArgGroup::new("switch_mode").required(false).multiple(false).args(["stash", "carry"])
))]
pub struct SwitchArgs {
    #[arg(help = REVISION_HELP, value_parser = crate::parse_text)]
    pub revision: String,
    #[arg(long, help = STASH_HELP)]
    pub stash: bool,
    #[arg(long, help = CARRY_HELP)]
    pub carry: bool,
    #[arg(long, help = INCLUDE_UNTRACKED_HELP)]
    pub include_untracked: bool,
}

pub async fn run(target: &Target, args: SwitchArgs) -> Result<Output, Failure> {
    match requested_choice(&args) {
        Some(choice) => with_changes(target, args.revision, choice, args.include_untracked).await,
        None => plain(target, args.revision).await,
    }
}

fn requested_choice(args: &SwitchArgs) -> Option<SwitchChangesChoice> {
    if args.carry {
        Some(SwitchChangesChoice::Carry)
    } else if args.stash {
        Some(SwitchChangesChoice::StashAndSwitch)
    } else {
        None
    }
}

async fn plain(target: &Target, revision: String) -> Result<Output, Failure> {
    let analysis =
        DirtySwitchAnalysisRequest { kind: DirtySwitchKind::Checkout, target: revision.clone() };
    let analyzed =
        target.mutate(MutationOperation::AnalyzeDirtySwitch { request: analysis }).await?;
    expect_mutation!(&analyzed, AnalyzeDirtySwitch(blockers), COMMAND);
    if let Some(blockers) = blockers {
        if !blockers.blocking_tracked_paths.is_empty()
            || !blockers.overwritten_untracked_paths.is_empty()
        {
            return Err(Error::Validation { reason: DIRTY_WORKTREE.to_owned() }.into());
        }
    }
    let result = target
        .mutate(MutationOperation::Checkout { request: CheckoutRequest { target: revision } })
        .await?;
    expect_mutation!(&result, Checkout(outcome), COMMAND);
    Output::new(COMMAND, &result, views::checkout(outcome))
}

async fn with_changes(
    target: &Target,
    revision: String,
    choice: SwitchChangesChoice,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let head_result = target.read(ReadOperation::ResolveHeadCommit {}).await?;
    expect_read!(head_result, ResolveHeadCommit(head_oid), COMMAND);
    let expected_head_oid = match head_oid {
        Some(oid) => oid,
        None => String::new(),
    };
    let request =
        SwitchWithChangesRequest { target: revision, choice, include_untracked, expected_head_oid };
    let result = target.mutate(MutationOperation::SwitchWithChanges { request }).await?;
    expect_mutation!(&result, SwitchWithChanges(outcome), COMMAND);
    Output::new(COMMAND, &result, views::switch(outcome))
}
