use crate::parse_text;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::{Args, ValueEnum};
use shared_errors::Error;
use shared_types::{ResetMode, ResetRequest, RevertRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const RESET_COMMAND: &str = "reset";
const REVERT_COMMAND: &str = "revert";
const BRANCH_HELP: &str = "Branch to reset";
const REV_HELP: &str = "Target commit, branch name or full object id";
const MODE_HELP: &str = "Reset mode";
const REVERT_REV_HELP: &str = "Commit to revert";
const MAINLINE_HELP: &str = "1-based parent index to use as the mainline for a merge commit";
const DEFAULT_MAINLINE: u32 = 1;
const HEAD_ALIAS: &str = "HEAD";
const HEAD_UNBORN: &str = "HEAD has no commit to resolve";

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
    #[arg(value_name = "REV", help = REVERT_REV_HELP, value_parser = parse_text)]
    pub rev: String,
    #[arg(long, value_name = "INDEX", help = MAINLINE_HELP, default_value_t = DEFAULT_MAINLINE)]
    pub mainline: u32,
}

pub async fn reset(args: ResetArgs, target: &Target) -> Result<Output, Failure> {
    let target_oid = resolve_rev(target, RESET_COMMAND, &args.rev).await?;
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
    let commit_oid = resolve_rev(target, REVERT_COMMAND, &args.rev).await?;
    let request = RevertRequest { commit_oid, mainline_parent_index: args.mainline };
    let result = target.mutate(MutationOperation::RevertCommit { request }).await?;
    let MutationResult::RevertCommit(outcome) = &result else {
        return Err(result_mismatch(REVERT_COMMAND));
    };
    let text = views::revert(outcome);
    Output::new(REVERT_COMMAND, &result, text)
}

pub async fn resolve_rev(
    target: &Target,
    command: &'static str,
    rev: &str,
) -> Result<String, Failure> {
    if rev == HEAD_ALIAS {
        let result = target.read(ReadOperation::Status {}).await?;
        let ReadResult::Status(status) = &result else {
            return Err(result_mismatch(command));
        };
        return match &status.head_sha {
            Some(sha) => Ok(sha.clone()),
            None => Err(Error::Validation { reason: HEAD_UNBORN.to_owned() }.into()),
        };
    }
    let result = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &result else {
        return Err(result_mismatch(command));
    };
    let found = branches.iter().find(|branch| branch.name == rev || branch.full_name == rev);
    match found {
        Some(branch) => Ok(branch.target_sha.clone()),
        None => Ok(rev.to_owned()),
    }
}
