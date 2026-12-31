use crate::copy;
use crate::reply::{Failure, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views::{conflict_location, sanitize};
use clap::{ArgGroup, Args};
use git_engine::{InProgressOperations, OpenSequence};
use shared_errors::{Error, ErrorClass};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "cherry-pick";
const ACTION_GROUP: &str = "cherry_pick_action";
const REVISIONS_HELP: &str = "Commits to apply in the given order";
const CONTINUE_HELP: &str = "Continue after resolving the current cherry-pick conflicts";
const ABORT_HELP: &str = "Abort cherry-picking and restore the original HEAD";
const SKIP_HELP: &str = "Skip the current commit and continue cherry-picking";
pub(super) const QUIT_HELP: &str =
    "Forget the open sequence; HEAD, index and files stay as they are";
const YES_HELP: &str = "Abort even if applied commits or staged changes are lost";
const ABORT_CONFIRM_REQUIRED: &str = "this abort takes back commits that are already applied or drops staged changes: use --quit to forget the sequence and keep them, or pass --yes";
const BLANK_REVISION: &str = "cherry-pick revision must not be blank";

#[derive(Debug, Args, PartialEq, Eq)]
#[command(group(ArgGroup::new(ACTION_GROUP).required(true).args(["revisions", "continue_cherry_pick", "abort_cherry_pick", "skip_cherry_pick", "forget_sequence"])))]
pub struct CherryPickArgs {
    #[arg(value_name = "REV", help = REVISIONS_HELP, value_parser = parse_revision, num_args = 1..)]
    pub revisions: Vec<String>,
    #[arg(long = "continue", help = CONTINUE_HELP)]
    pub continue_cherry_pick: bool,
    #[arg(long = "abort", help = ABORT_HELP)]
    pub abort_cherry_pick: bool,
    #[arg(long = "skip", help = SKIP_HELP)]
    pub skip_cherry_pick: bool,
    #[arg(long = "quit", help = QUIT_HELP)]
    pub forget_sequence: bool,
    #[command(flatten)]
    pub consent: AbortConsent,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct AbortConsent {
    #[arg(long, help = YES_HELP)]
    pub yes: bool,
}

impl AbortConsent {
    pub(super) async fn check(
        &self,
        target: &Target,
        command: &'static str,
    ) -> Result<(), Failure> {
        if self.yes {
            return Ok(());
        }
        let progress = target.read(ReadOperation::InProgressOperations {}).await?;
        expect_read!(
            progress,
            InProgressOperations(InProgressOperations { open_sequence, .. }),
            command
        );
        if open_sequence == Some(OpenSequence::AbortDiscards) {
            return Err(Error::Validation { reason: ABORT_CONFIRM_REQUIRED.to_owned() }.into());
        }
        Ok(())
    }
}

fn parse_revision(value: &str) -> Result<String, Error> {
    if value.trim().is_empty() {
        return Err(Error::Validation { reason: BLANK_REVISION.to_owned() });
    }
    Ok(value.to_owned())
}

type Picked = fn(String) -> String;

pub async fn run(args: CherryPickArgs, target: &Target) -> Result<Output, Failure> {
    let (operation, label): (_, Picked) = if args.continue_cherry_pick {
        (MutationOperation::ContinueCherryPick {}, copy::cherry_pick_continued)
    } else if args.abort_cherry_pick {
        args.consent.check(target, COMMAND).await?;
        (MutationOperation::AbortCherryPick {}, copy::cherry_pick_aborted)
    } else if args.skip_cherry_pick {
        (MutationOperation::SkipCherryPick {}, copy::cherry_pick_skipped)
    } else if args.forget_sequence {
        (MutationOperation::ForgetSequence {}, copy::cherry_pick_forgotten)
    } else {
        (
            MutationOperation::CherryPickCommits { revisions: args.revisions, expected_head: None },
            copy::cherry_pick_done,
        )
    };
    let result = target.mutate(operation.clone()).await?;
    if !result.matches(&operation) {
        return Err(result_mismatch(COMMAND));
    }
    let (commit, conflicted) = match &result {
        MutationResult::CherryPickCommits(outcome)
        | MutationResult::ContinueCherryPick(outcome)
        | MutationResult::SkipCherryPick(outcome) => (&outcome.commit, outcome.conflict.is_some()),
        MutationResult::AbortCherryPick(commit) | MutationResult::ForgetSequence(commit) => {
            (commit, false)
        }
        _ => return Err(result_mismatch(COMMAND)),
    };
    let label: Picked = if conflicted { copy::cherry_pick_conflicted } else { label };
    let mut text = format!("{}\n", label(sanitize(&commit.commit_oid)));
    if conflicted {
        text.push_str(&conflict_location(&target.conflicted_paths().await));
    }
    let kept = commit.stderr.as_ref().map(|_| copy::CHERRY_PICK_HEAD_KEPT.to_owned());
    let output = Output::new(COMMAND, &result, text)?.with_warning(kept);
    if conflicted { Ok(output.with_exit_class(ErrorClass::Conflict)) } else { Ok(output) }
}
