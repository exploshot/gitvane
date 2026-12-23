use crate::reply::{Failure, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views::sanitize;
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
const PICKED_TEXT: &str = "Cherry-picked to";
const CONTINUED_TEXT: &str = "Cherry-pick continued at";
const ABORTED_TEXT: &str = "Cherry-pick aborted at";
const SKIPPED_TEXT: &str = "Cherry-pick skipped to";
pub(super) const FORGOTTEN_TEXT: &str = "Sequence forgotten; HEAD remains at";
pub(super) const HEAD_KEPT_TEXT: &str =
    "the sequence is ended, but HEAD was not reset: it had moved since the last step";
const CONFLICTED_TEXT: &str = "Cherry-pick stopped on conflicts at";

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

pub async fn run(args: CherryPickArgs, target: &Target) -> Result<Output, Failure> {
    let (operation, label) = if args.continue_cherry_pick {
        (MutationOperation::ContinueCherryPick {}, CONTINUED_TEXT)
    } else if args.abort_cherry_pick {
        args.consent.check(target, COMMAND).await?;
        (MutationOperation::AbortCherryPick {}, ABORTED_TEXT)
    } else if args.skip_cherry_pick {
        (MutationOperation::SkipCherryPick {}, SKIPPED_TEXT)
    } else if args.forget_sequence {
        (MutationOperation::ForgetSequence {}, FORGOTTEN_TEXT)
    } else {
        (MutationOperation::CherryPickCommits { revisions: args.revisions }, PICKED_TEXT)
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
    let label = if conflicted { CONFLICTED_TEXT } else { label };
    let mut text = format!("{label} {}\n", sanitize(&commit.commit_oid));
    if conflicted {
        text.push_str(&conflicted_paths_text(target).await?);
    }
    let kept = commit.stderr.as_ref().map(|_| HEAD_KEPT_TEXT.to_owned());
    let output = Output::new(COMMAND, &result, text)?.with_warning(kept);
    if conflicted { Ok(output.with_exit_class(ErrorClass::Conflict)) } else { Ok(output) }
}

async fn conflicted_paths_text(target: &Target) -> Result<String, Failure> {
    let result = target.read(ReadOperation::MergeConflicts {}).await?;
    expect_read!(&result, MergeConflicts(conflicts), COMMAND);
    let paths: Vec<String> = conflicts.iter().map(|conflict| sanitize(&conflict.path)).collect();
    Ok(format!(
        "conflicts in {}; run `gv conflicts list` to see them all\n",
        shared_errors::render_bounded_conflict_paths(&paths)
    ))
}
