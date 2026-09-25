use crate::commands::revision::resolve_revision;
use crate::parse_text;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::{RebasePause, RebasePlan, RebaseRecoveryEntry};
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const PLAN_ABOUT: &str = "Build a rebase plan onto an upstream";
const RUN_ABOUT: &str = "Build and execute a rebase onto an upstream";
const CONTINUE_ABOUT: &str = "Continue a paused rebase";
const ABORT_ABOUT: &str = "Abort a paused rebase and restore the original head";
const RECOVERIES_ABOUT: &str = "List recoverable rebase sequencer states";
const PLAN_COMMAND: &str = "rebase.plan";
const RUN_COMMAND: &str = "rebase.run";
const CONTINUE_COMMAND: &str = "rebase.continue";
const ABORT_COMMAND: &str = "rebase.abort";
const RECOVERIES_COMMAND: &str = "rebase.recoveries";
const UPSTREAM_HELP: &str = "Upstream branch, commit or full object id";
const HEAD_ALIAS: &str = "HEAD";
const NO_PAUSE: &str = "no paused rebase is recoverable in this repository";
const AMBIGUOUS_PAUSE: &str = "more than one paused rebase is recoverable in this repository";
const REBASE_STEP_COUNT_OVERFLOW: &str = "rebase step count exceeds the supported range";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const NATIVE_CONTINUE_OPERATION: &str = "continueRebase";
const NATIVE_ABORT_OPERATION: &str = "abortRebase";
const NATIVE_ABORTED_PHASE: &str = "aborted";
const NATIVE_CONTINUE_TEXT: &str = "Rebase completed at";
const NATIVE_ABORT_TEXT: &str = "Rebase aborted at";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RebaseCommand {
    #[command(about = PLAN_ABOUT)]
    Plan {
        #[arg(value_name = "UPSTREAM", help = UPSTREAM_HELP, value_parser = parse_text)]
        upstream: String,
    },
    #[command(about = RUN_ABOUT)]
    Run {
        #[arg(value_name = "UPSTREAM", help = UPSTREAM_HELP, value_parser = parse_text)]
        upstream: String,
    },
    #[command(about = CONTINUE_ABOUT)]
    Continue,
    #[command(about = ABORT_ABOUT)]
    Abort,
    #[command(about = RECOVERIES_ABOUT)]
    Recoveries,
}

pub async fn run(command: RebaseCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RebaseCommand::Plan { upstream } => plan(target, &upstream).await,
        RebaseCommand::Run { upstream } => run_rebase(target, &upstream).await,
        RebaseCommand::Continue => continue_rebase(target).await,
        RebaseCommand::Abort => abort_rebase(target).await,
        RebaseCommand::Recoveries => recoveries(target).await,
    }
}

async fn plan(target: &Target, upstream: &str) -> Result<Output, Failure> {
    let upstream_oid = resolve_revision(target, PLAN_COMMAND, upstream).await?;
    let head_oid = resolve_revision(target, PLAN_COMMAND, HEAD_ALIAS).await?;
    let result = target.read(ReadOperation::BuildRebase { upstream_oid, head_oid }).await?;
    let ReadResult::BuildRebase(built) = &result else {
        return Err(result_mismatch(PLAN_COMMAND));
    };
    let text = views::rebase_plan(built);
    Output::new(PLAN_COMMAND, &result, text)
}

async fn resolved_plan(
    target: &Target,
    command: &'static str,
    upstream: &str,
) -> Result<RebasePlan, Failure> {
    let upstream_oid = resolve_revision(target, command, upstream).await?;
    let head_oid = resolve_revision(target, command, HEAD_ALIAS).await?;
    let result = target.read(ReadOperation::BuildRebase { upstream_oid, head_oid }).await?;
    match result {
        ReadResult::BuildRebase(built) => Ok(built),
        _ => Err(result_mismatch(command)),
    }
}

async fn run_rebase(target: &Target, upstream: &str) -> Result<Output, Failure> {
    let built = resolved_plan(target, RUN_COMMAND, upstream).await?;
    if let Target::Local(local) = target {
        let step_count = u32::try_from(built.steps.len()).map_err(|_| Error::Rebase {
            step: RUN_COMMAND,
            detail: REBASE_STEP_COUNT_OVERFLOW.to_owned(),
        })?;
        let upstream_oid = built.upstream_oid.clone();
        let head_oid = built.head_oid.clone();
        let execution = local
            .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
                let path = canonical.to_str().ok_or_else(|| Error::Validation {
                    reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                })?;
                git_engine::run_native_rebase(path, &upstream_oid, &head_oid, step_count)
            })
            .await?;
        let result = MutationResult::ExecuteRebase(execution);
        let MutationResult::ExecuteRebase(execution) = &result else {
            return Err(result_mismatch(RUN_COMMAND));
        };
        let text = views::rebase_execution(execution);
        return Output::new(RUN_COMMAND, &result, text);
    }
    let result = target.mutate(MutationOperation::ExecuteRebase { plan: built }).await?;
    let MutationResult::ExecuteRebase(execution) = &result else {
        return Err(result_mismatch(RUN_COMMAND));
    };
    let text = views::rebase_execution(execution);
    Output::new(RUN_COMMAND, &result, text)
}

async fn paused(target: &Target, command: &'static str) -> Result<RebasePause, Failure> {
    let result = target.read(ReadOperation::RebaseRecoveries {}).await?;
    let ReadResult::RebaseRecoveries(listing) = &result else {
        return Err(result_mismatch(command));
    };
    let mut pauses = listing.entries.iter().filter_map(|entry| match entry {
        RebaseRecoveryEntry::Available(recovery) if recovery.can_continue || recovery.can_abort => {
            recovery.execution.pause.clone()
        }
        _ => None,
    });
    match (pauses.next(), pauses.next()) {
        (Some(pause), None) => Ok(pause),
        (None, _) => Err(Error::Validation { reason: NO_PAUSE.to_owned() }.into()),
        (Some(_), Some(_)) => Err(Error::Validation { reason: AMBIGUOUS_PAUSE.to_owned() }.into()),
    }
}

async fn continue_rebase(target: &Target) -> Result<Output, Failure> {
    if let Target::Local(local) = target {
        let path = local
            .path()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        if git_engine::native_rebase_in_progress(path)? {
            let outcome = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
                    let path = canonical.to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    git_engine::continue_native_rebase(path)
                })
                .await?;
            let text = format!("{NATIVE_CONTINUE_TEXT} {}\n", outcome.commit_oid);
            let result = serde_json::json!({
                "operation": NATIVE_CONTINUE_OPERATION,
                "data": outcome,
            });
            return Output::new(CONTINUE_COMMAND, &result, text);
        }
    }
    let pause = paused(target, CONTINUE_COMMAND).await?;
    let result = target.mutate(MutationOperation::ContinueRebase { pause }).await?;
    let MutationResult::ContinueRebase(execution) = &result else {
        return Err(result_mismatch(CONTINUE_COMMAND));
    };
    let text = views::rebase_execution(execution);
    Output::new(CONTINUE_COMMAND, &result, text)
}

async fn abort_rebase(target: &Target) -> Result<Output, Failure> {
    if let Target::Local(local) = target {
        let path = local
            .path()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        if git_engine::native_rebase_in_progress(path)? {
            let outcome = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
                    let path = canonical.to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    git_engine::abort_native_rebase(path)
                })
                .await?;
            let text = format!("{NATIVE_ABORT_TEXT} {}\n", outcome.commit_oid);
            let result = serde_json::json!({
                "operation": NATIVE_ABORT_OPERATION,
                "data": {"phase": NATIVE_ABORTED_PHASE, "commitOid": outcome.commit_oid},
            });
            return Output::new(ABORT_COMMAND, &result, text);
        }
    }
    let pause = paused(target, ABORT_COMMAND).await?;
    let result = target.mutate(MutationOperation::AbortRebase { pause }).await?;
    let MutationResult::AbortRebase(recovery) = &result else {
        return Err(result_mismatch(ABORT_COMMAND));
    };
    let text = views::rebase_abort(recovery);
    Output::new(ABORT_COMMAND, &result, text)
}

async fn recoveries(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::RebaseRecoveries {}).await?;
    let ReadResult::RebaseRecoveries(listing) = &result else {
        return Err(result_mismatch(RECOVERIES_COMMAND));
    };
    let text = views::rebase_recoveries(listing);
    Output::new(RECOVERIES_COMMAND, &result, text)
}
