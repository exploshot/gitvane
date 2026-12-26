use crate::commands::cherry_pick::{AbortConsent, FORGOTTEN_TEXT, HEAD_KEPT_TEXT, QUIT_HELP};
use crate::commands::revision::resolve_revision;
use crate::commands::stage;
use crate::parse_text;
use crate::reply::{Failure, Output, expect_mutation};
use crate::target::Target;
use crate::views;
use clap::Args;
use shared_errors::Error;
use shared_types::{ResetMode, ResetRequest, RevertRequest};
use workspace_runtime::mutations::MutationOperation;

const RESET_COMMAND: &str = "reset";
const REVERT_COMMAND: &str = "revert";
const OPERANDS_HELP: &str = "With --mode: the branch to reset and the target commit, branch name or full object id; without: paths to remove from the index, leaving the worktree";
const MODE_REQUIRED: &str =
    "operand resolves as a revision; to reset a branch pass --mode <soft|mixed|hard> BRANCH REV";
const BRANCH_REV_REQUIRED: &str = "--mode requires exactly a branch and a revision";
const EXPECTED_OID_HELP: &str = "Require this branch tip and a clean worktree; resets the branch in whichever worktree holds it";
const CONFIRM_WITHOUT_BACKUP_HELP: &str = "Proceed even if a backup cannot be saved first";
const MODE_HELP: &str = "Reset mode";
const REVERT_REV_HELP: &str = "Commit to revert";
const MAINLINE_HELP: &str = "1-based parent index to use as the mainline for a merge commit";
const REVERT_REV_REQUIRED: &str = "a revision or revert control flag is required";
const REVERT_CONTINUE_HELP: &str = "Continue a paused revert after resolving conflicts";
const REVERT_ABORT_HELP: &str = "Abort a paused revert and restore the original state";
const REVERT_NO_COMMIT_HELP: &str = "Stage the inverse changes without creating a commit";
const REVERT_ABORT_ON_CONFLICT_HELP: &str = "Abort the revert if it conflicts, as the GUI does";
const REVERT_NO_COMMIT_TEXT: &str = "Revert staged; HEAD remains at";
const REVERT_CONTINUE_TEXT: &str = "Revert completed at";
const REVERT_ABORT_TEXT: &str = "Revert aborted at";

crate::value_enum! { pub enum ResetModeArg => ResetMode { Soft, Mixed, Hard, } }

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ResetArgs {
    #[arg(value_name = "BRANCH REV | PATH", required = true, help = OPERANDS_HELP, value_parser = parse_text)]
    pub operands: Vec<String>,
    #[arg(long, value_enum, value_name = "MODE", help = MODE_HELP)]
    pub mode: Option<ResetModeArg>,
    #[arg(long, value_name = "OID", requires = "mode", help = EXPECTED_OID_HELP, value_parser = parse_text)]
    pub expected_oid: Option<String>,
    #[arg(long, requires = "mode", help = CONFIRM_WITHOUT_BACKUP_HELP)]
    pub confirm_without_backup: bool,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct RevertArgs {
    #[arg(value_name = "REV", help = REVERT_REV_HELP, value_parser = parse_text, conflicts_with_all = ["continue_revert", "abort_revert", "forget_sequence"])]
    pub rev: Option<String>,
    #[arg(long, value_name = "INDEX", help = MAINLINE_HELP)]
    pub mainline: Option<u32>,
    #[arg(long = "continue", help = REVERT_CONTINUE_HELP, conflicts_with_all = ["abort_revert", "forget_sequence"])]
    pub continue_revert: bool,
    #[arg(long = "abort", help = REVERT_ABORT_HELP, conflicts_with = "forget_sequence")]
    pub abort_revert: bool,
    #[arg(long = "quit", help = QUIT_HELP)]
    pub forget_sequence: bool,
    #[command(flatten)]
    pub consent: AbortConsent,
    #[arg(short = 'n', long, help = REVERT_NO_COMMIT_HELP, conflicts_with_all = ["continue_revert", "abort_revert", "forget_sequence"])]
    pub no_commit: bool,
    #[arg(long, help = REVERT_ABORT_ON_CONFLICT_HELP, conflicts_with_all = ["continue_revert", "abort_revert", "forget_sequence", "no_commit"])]
    pub abort_on_conflict: bool,
}

pub async fn reset(args: ResetArgs, target: &Target) -> Result<Output, Failure> {
    let Some(mode) = args.mode else {
        return reset_paths(&args.operands, target).await;
    };
    let [branch, rev] = <[String; 2]>::try_from(args.operands)
        .map_err(|_| Error::Validation { reason: BRANCH_REV_REQUIRED.to_owned() })?;
    let target_oid = resolve_revision(target, RESET_COMMAND, &rev).await?;
    let branch_name = branch.clone();
    let left_behind = super::git::reset_note(target, &branch_name, &target_oid).await;
    let request = ResetRequest {
        branch_name: branch,
        target_oid,
        target_expression: Some(rev),
        mode: mode.into(),
        expected_oid: args.expected_oid,
        confirm_without_backup: args.confirm_without_backup,
        confirmed_unsaved_paths: Vec::new(),
    };
    let result = target.mutate(MutationOperation::ResetBranch { request }).await?;
    expect_mutation!(&result, ResetBranch(outcome), RESET_COMMAND);
    let text = views::reset(&branch_name, outcome);
    Ok(Output::new(RESET_COMMAND, &result, text)?.with_warning(left_behind))
}

async fn reset_paths(operands: &[String], target: &Target) -> Result<Output, Failure> {
    match stage::unstage_paths(RESET_COMMAND, operands, target).await {
        Err(failure) if failure.code() == stage::PATHSPEC_UNMATCHED_CODE => {
            match operands.first() {
                Some(revision)
                    if resolve_revision(target, RESET_COMMAND, revision).await.is_ok() =>
                {
                    Err(Error::Validation { reason: MODE_REQUIRED.to_owned() }.into())
                }
                _ => Err(failure),
            }
        }
        outcome => outcome,
    }
}

pub async fn revert(args: RevertArgs, target: &Target) -> Result<Output, Failure> {
    if args.continue_revert || args.abort_revert {
        if args.continue_revert {
            let result = target.mutate(MutationOperation::ContinueRevert {}).await?;
            expect_mutation!(&result, ContinueRevert(outcome), REVERT_COMMAND);
            let text = format!("{REVERT_CONTINUE_TEXT} {}\n", outcome.commit_oid);
            return Output::new(REVERT_COMMAND, &result, text);
        }
        args.consent.check(target, REVERT_COMMAND).await?;
        let result = target.mutate(MutationOperation::AbortRevert {}).await?;
        expect_mutation!(&result, AbortRevert(outcome), REVERT_COMMAND);
        let text = format!("{REVERT_ABORT_TEXT} {}\n", outcome.commit_oid);
        let kept = outcome.stderr.as_ref().map(|_| HEAD_KEPT_TEXT.to_owned());
        return Ok(Output::new(REVERT_COMMAND, &result, text)?.with_warning(kept));
    }
    if args.forget_sequence {
        let result = target.mutate(MutationOperation::ForgetSequence {}).await?;
        expect_mutation!(&result, ForgetSequence(outcome), REVERT_COMMAND);
        let text = format!("{FORGOTTEN_TEXT} {}\n", outcome.commit_oid);
        return Output::new(REVERT_COMMAND, &result, text);
    }
    let rev =
        args.rev.ok_or_else(|| Error::Validation { reason: REVERT_REV_REQUIRED.to_owned() })?;
    let commit_oid = resolve_revision(target, REVERT_COMMAND, &rev).await?;
    let request = RevertRequest { commit_oid, mainline_parent_index: args.mainline };
    if args.no_commit {
        let result = target.mutate(MutationOperation::RevertNoCommit { request }).await?;
        expect_mutation!(&result, RevertNoCommit(outcome), REVERT_COMMAND);
        let text = format!("{REVERT_NO_COMMIT_TEXT} {}\n", outcome.commit_oid);
        return Output::new(REVERT_COMMAND, &result, text);
    }
    if args.abort_on_conflict {
        let result =
            target.mutate(MutationOperation::RevertCommit { request, expected_head: None }).await?;
        expect_mutation!(&result, RevertCommit(outcome), REVERT_COMMAND);
        let text = views::revert(outcome);
        return Output::new(REVERT_COMMAND, &result, text);
    }
    let result = target.mutate(MutationOperation::RevertCommitRecoverable { request }).await?;
    expect_mutation!(&result, RevertCommitRecoverable(outcome), REVERT_COMMAND);
    let text = views::revert(outcome);
    Output::new(REVERT_COMMAND, &result, text)
}
