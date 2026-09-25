use crate::commands::revision::resolve_revision;
use crate::parse_text;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::{Args, ValueEnum};
use shared_errors::Error;
use shared_types::{ResetMode, ResetRequest, RevertRequest};
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const RESET_COMMAND: &str = "reset";
const REVERT_COMMAND: &str = "revert";
const BRANCH_HELP: &str = "Branch to reset";
const REV_HELP: &str = "Target commit, branch name or full object id";
const MODE_HELP: &str = "Reset mode";
const REVERT_REV_HELP: &str = "Commit to revert";
const MAINLINE_HELP: &str = "1-based parent index to use as the mainline for a merge commit";
const DEFAULT_MAINLINE: u32 = 1;
const REVERT_REV_REQUIRED: &str = "a revision or revert control flag is required";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const REVERT_CONTINUE_OPERATION: &str = "continueRevert";
const REVERT_ABORT_OPERATION: &str = "abortRevert";
const REVERT_CONTINUE_TEXT: &str = "Revert completed at";
const REVERT_ABORT_TEXT: &str = "Revert aborted at";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ResetModeArg {
    Soft,
    Mixed,
    Hard,
}

impl From<ResetModeArg> for ResetMode {
    fn from(value: ResetModeArg) -> Self {
        match value {
            ResetModeArg::Soft => Self::Soft,
            ResetModeArg::Mixed => Self::Mixed,
            ResetModeArg::Hard => Self::Hard,
        }
    }
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ResetArgs {
    #[arg(value_name = "BRANCH", help = BRANCH_HELP, value_parser = parse_text)]
    pub branch: String,
    #[arg(value_name = "REV", help = REV_HELP, value_parser = parse_text)]
    pub rev: String,
    #[arg(long, value_enum, value_name = "MODE", help = MODE_HELP)]
    pub mode: ResetModeArg,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct RevertArgs {
    #[arg(value_name = "REV", help = REVERT_REV_HELP, value_parser = parse_text, conflicts_with_all = ["continue_revert", "abort_revert"])]
    pub rev: Option<String>,
    #[arg(long, value_name = "INDEX", help = MAINLINE_HELP, default_value_t = DEFAULT_MAINLINE)]
    pub mainline: u32,
    #[arg(long = "continue", conflicts_with = "abort_revert")]
    pub continue_revert: bool,
    #[arg(long = "abort")]
    pub abort_revert: bool,
}

pub async fn reset(args: ResetArgs, target: &Target) -> Result<Output, Failure> {
    let target_oid = resolve_revision(target, RESET_COMMAND, &args.rev).await?;
    let branch_name = args.branch.clone();
    let request = ResetRequest { branch_name: args.branch, target_oid, mode: args.mode.into() };
    let result = target.mutate(MutationOperation::ResetBranch { request }).await?;
    let MutationResult::ResetBranch(outcome) = &result else {
        return Err(result_mismatch(RESET_COMMAND));
    };
    let text = views::reset(&branch_name, outcome);
    Output::new(RESET_COMMAND, &result, text)
}

pub async fn revert(args: RevertArgs, target: &Target) -> Result<Output, Failure> {
    if args.continue_revert || args.abort_revert {
        let local = target.local()?;
        if args.continue_revert {
            let outcome = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
                    let path = canonical.to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    git_engine::continue_revert(path)
                })
                .await?;
            let text = format!("{REVERT_CONTINUE_TEXT} {}\n", outcome.commit_oid);
            let result = serde_json::json!({
                "operation": REVERT_CONTINUE_OPERATION,
                "data": outcome,
            });
            return Output::new(REVERT_COMMAND, &result, text);
        }
        let outcome = local
            .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
                let path = canonical.to_str().ok_or_else(|| Error::Validation {
                    reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                })?;
                git_engine::abort_revert(path)
            })
            .await?;
        let text = format!("{REVERT_ABORT_TEXT} {}\n", outcome.commit_oid);
        let result = serde_json::json!({
            "operation": REVERT_ABORT_OPERATION,
            "data": outcome,
        });
        return Output::new(REVERT_COMMAND, &result, text);
    }
    let rev =
        args.rev.ok_or_else(|| Error::Validation { reason: REVERT_REV_REQUIRED.to_owned() })?;
    let commit_oid = resolve_revision(target, REVERT_COMMAND, &rev).await?;
    let request = RevertRequest { commit_oid, mainline_parent_index: args.mainline };
    let result = target.mutate(MutationOperation::RevertCommit { request }).await?;
    let MutationResult::RevertCommit(outcome) = &result else {
        return Err(result_mismatch(REVERT_COMMAND));
    };
    let text = views::revert(outcome);
    Output::new(REVERT_COMMAND, &result, text)
}
