use super::git::warn_rewrite;
use crate::commands::revision::resolve_revision;
use crate::parse_text;
use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use git_engine::InProgressOperations;
use shared_errors::Error;
use shared_types::{
    DestructiveOperation, RebaseAction, RebasePause, RebaseRecoveryEntry, RebaseStepMessage,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const PLAN_ABOUT: &str = "Build a rebase plan onto an upstream";
const AVAILABILITY_ABOUT: &str =
    "Report whether the commits above an upstream can be rebased interactively";
const AUTOSQUASH_HELP: &str = "Fold fixup! and squash! commits into the commits they name";
const RUN_ABOUT: &str = "Build and execute a rebase onto an upstream";
const CONTINUE_ABOUT: &str = "Continue a paused rebase";
const CONTINUE_MESSAGE_HELP: &str =
    "New commit message for a step that rewrites one (reword, fixup -c, merge -c)";
const MESSAGE_NOT_TAKEN: &str =
    "no step of this rebase is waiting for a commit message; continue without --message";
const SKIP_ABOUT: &str = "Skip the paused commit and continue rebasing";
const ABORT_ABOUT: &str = "Abort a paused rebase and restore the original head";
const RECOVERIES_ABOUT: &str = "List recoverable rebase sequencer states";
const PLAN_COMMAND: &str = "rebase.plan";
const AVAILABILITY_COMMAND: &str = "rebase.availability";
const RUN_COMMAND: &str = "rebase.run";
const CONTINUE_COMMAND: &str = "rebase.continue";
const SKIP_COMMAND: &str = "rebase.skip";
const ABORT_COMMAND: &str = "rebase.abort";
const RECOVERIES_COMMAND: &str = "rebase.recoveries";
const UPSTREAM_HELP: &str = "Upstream branch, commit or full object id";
const ONTO_HELP: &str = "New base branch, commit or full object id";
const HEAD_ALIAS: &str = "HEAD";
const AMBIGUOUS_PAUSE: &str =
    "both a native rebase and an older paused rebase are recoverable in this repository";
const MULTIPLE_LEGACY_PAUSES: &str =
    "more than one paused rebase is recoverable in this repository";
const NATIVE_CONTINUE_TEXT: &str = "Rebase completed at";
const NATIVE_SKIP_TEXT: &str = "Rebase advanced to";
const KEEP_CHANGES_HELP: &str =
    "Abort although changes made by hand are lost, and keep them with the discarded changes";
const CONFIRM_WITHOUT_BACKUP_HELP: &str = "Abort even though not every change can be saved";
const NATIVE_ABORT_TEXT: &str = "Rebase aborted at";
const LEGACY_SKIP_UNSUPPORTED: &str = "skip requires a paused native rebase";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RebaseCommand {
    #[command(about = PLAN_ABOUT)]
    Plan {
        #[arg(value_name = "UPSTREAM", help = UPSTREAM_HELP, value_parser = parse_text)]
        upstream: String,
    },
    #[command(about = AVAILABILITY_ABOUT)]
    Availability {
        #[arg(value_name = "UPSTREAM", help = UPSTREAM_HELP, value_parser = parse_text)]
        upstream: String,
    },
    #[command(about = RUN_ABOUT)]
    Run {
        #[arg(value_name = "UPSTREAM", help = UPSTREAM_HELP, value_parser = parse_text)]
        upstream: String,
        #[arg(long, value_name = "NEWBASE", help = ONTO_HELP, value_parser = parse_text)]
        onto: Option<String>,
        #[arg(long, help = AUTOSQUASH_HELP, conflicts_with = "onto")]
        autosquash: bool,
        #[arg(long, help = views::REWRITE_CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = CONTINUE_ABOUT)]
    Continue {
        #[arg(short, long, help = CONTINUE_MESSAGE_HELP, value_parser = crate::parse_text)]
        message: Option<String>,
    },
    #[command(about = SKIP_ABOUT)]
    Skip,
    #[command(about = ABORT_ABOUT)]
    Abort {
        #[arg(long, help = KEEP_CHANGES_HELP)]
        keep_changes: bool,
        #[arg(long, requires = "keep_changes", help = CONFIRM_WITHOUT_BACKUP_HELP)]
        confirm_without_backup: bool,
    },
    #[command(about = RECOVERIES_ABOUT)]
    Recoveries,
}

pub async fn run(command: RebaseCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RebaseCommand::Plan { upstream } => plan(target, &upstream).await,
        RebaseCommand::Availability { upstream } => availability(target, &upstream).await,
        RebaseCommand::Run { upstream, onto, autosquash, yes } => {
            if autosquash {
                autosquash_rebase(target, &upstream, yes).await
            } else {
                run_rebase(target, &upstream, onto.as_deref(), yes).await
            }
        }
        RebaseCommand::Continue { message } => continue_rebase(target, message).await,
        RebaseCommand::Skip => skip_rebase(target).await,
        RebaseCommand::Abort { keep_changes, confirm_without_backup } => {
            abort_rebase(target, keep_changes, confirm_without_backup).await
        }
        RebaseCommand::Recoveries => recoveries(target).await,
    }
}

async fn plan(target: &Target, upstream: &str) -> Result<Output, Failure> {
    let upstream_oid = resolve_revision(target, PLAN_COMMAND, upstream).await?;
    let head_oid = resolve_revision(target, PLAN_COMMAND, HEAD_ALIAS).await?;
    let result = target.read(ReadOperation::BuildRebase { upstream_oid, head_oid }).await?;
    expect_read!(&result, BuildRebase(built), PLAN_COMMAND);
    let text = views::rebase_plan(built);
    Output::new(PLAN_COMMAND, &result, text)
}

async fn availability(target: &Target, upstream: &str) -> Result<Output, Failure> {
    let upstream_oid = resolve_revision(target, AVAILABILITY_COMMAND, upstream).await?;
    let head_oid = resolve_revision(target, AVAILABILITY_COMMAND, HEAD_ALIAS).await?;
    let result = target.read(ReadOperation::RebaseAvailability { upstream_oid, head_oid }).await?;
    expect_read!(&result, RebaseAvailability(availability), AVAILABILITY_COMMAND);
    let text = views::rebase_availability(availability);
    Output::new(AVAILABILITY_COMMAND, &result, text)
}

async fn run_rebase(
    target: &Target,
    upstream: &str,
    onto: Option<&str>,
    yes: bool,
) -> Result<Output, Failure> {
    let upstream_oid = resolve_revision(target, RUN_COMMAND, upstream).await?;
    let newbase_oid = match onto {
        Some(revision) => Some(resolve_revision(target, RUN_COMMAND, revision).await?),
        None => None,
    };
    let expected_head_oid = resolve_revision(target, RUN_COMMAND, HEAD_ALIAS).await?;
    let operation = DestructiveOperation::RewriteRange {
        upstream_oid: Some(upstream_oid.clone()),
        head_oid: expected_head_oid.clone(),
    };
    warn_rewrite(target, operation, yes).await?;
    let result = target
        .mutate(MutationOperation::RunNativeRebase {
            upstream_oid,
            newbase_oid,
            expected_head_oid,
            keep_other_branches: false,
        })
        .await?;
    expect_mutation!(&result, RunNativeRebase(execution), RUN_COMMAND);
    let text = views::rebase_execution(execution);
    Output::new(RUN_COMMAND, &result, text)
}

async fn autosquash_rebase(target: &Target, upstream: &str, yes: bool) -> Result<Output, Failure> {
    let upstream_oid = resolve_revision(target, RUN_COMMAND, upstream).await?;
    let head_oid = resolve_revision(target, RUN_COMMAND, HEAD_ALIAS).await?;
    let read = ReadOperation::BuildRebase {
        upstream_oid: upstream_oid.clone(),
        head_oid: head_oid.clone(),
    };
    let result = target.read(read).await?;
    expect_read!(result, BuildRebase(built), RUN_COMMAND);
    let plan = git_engine::autosquash_rebase_plan(built);
    if plan.steps.iter().all(|step| step.action == RebaseAction::Pick) {
        return run_rebase(target, upstream, None, yes).await;
    }
    let operation =
        DestructiveOperation::RewriteRange { upstream_oid: Some(upstream_oid), head_oid };
    warn_rewrite(target, operation, yes).await?;
    let result = target.mutate(MutationOperation::ExecuteRebase { plan }).await?;
    expect_mutation!(&result, ExecuteRebase(execution), RUN_COMMAND);
    let text = views::rebase_execution(execution);
    Output::new(RUN_COMMAND, &result, text)
}

async fn paused(target: &Target, command: &'static str) -> Result<Option<RebasePause>, Failure> {
    let progress = target.read(ReadOperation::InProgressOperations {}).await?;
    expect_read!(
        progress,
        InProgressOperations(InProgressOperations { rebasing: native_active, .. }),
        command
    );
    let result = target.read(ReadOperation::RebaseRecoveries {}).await?;
    expect_read!(&result, RebaseRecoveries(listing), command);
    if native_active {
        if listing.entries.iter().any(|entry| {
            matches!(entry, RebaseRecoveryEntry::Available(recovery) if recovery.can_continue || recovery.can_abort)
        }) {
            return Err(Error::Validation { reason: AMBIGUOUS_PAUSE.to_owned() }.into());
        }
        return Ok(None);
    }
    let mut pauses = listing.entries.iter().filter_map(|entry| match entry {
        RebaseRecoveryEntry::Available(recovery) if recovery.can_continue || recovery.can_abort => {
            recovery.execution.pause.clone()
        }
        _ => None,
    });
    let first = pauses.next();
    match (first, pauses.next()) {
        (Some(pause), None) => Ok(Some(pause)),
        (None, _) => Ok(None),
        (Some(_), Some(_)) => {
            Err(Error::Validation { reason: MULTIPLE_LEGACY_PAUSES.to_owned() }.into())
        }
    }
}

async fn continue_rebase(target: &Target, message: Option<String>) -> Result<Output, Failure> {
    let Some(pause) = paused(target, CONTINUE_COMMAND).await? else {
        let message = match message {
            Some(message) => Some(waiting_step(target, message).await?),
            None => None,
        };
        let result = target.mutate(MutationOperation::ContinueNativeRebase { message }).await?;
        expect_mutation!(&result, ContinueNativeRebase(outcome), CONTINUE_COMMAND);
        let text = format!("{NATIVE_CONTINUE_TEXT} {}\n", outcome.commit_oid);
        return Output::new(CONTINUE_COMMAND, &result, text);
    };
    if message.is_some() {
        let reason = MESSAGE_NOT_TAKEN.to_owned();
        return Err(Error::Validation { reason }.into());
    }
    let result = target.mutate(MutationOperation::ContinueRebase { pause }).await?;
    expect_mutation!(&result, ContinueRebase(execution), CONTINUE_COMMAND);
    let text = views::rebase_execution(execution);
    Output::new(CONTINUE_COMMAND, &result, text)
}

async fn waiting_step(target: &Target, message: String) -> Result<RebaseStepMessage, Failure> {
    let result = target.read(ReadOperation::WaitingRebaseStep {}).await?;
    expect_read!(result, WaitingRebaseStep(waiting), CONTINUE_COMMAND);
    match waiting {
        Some(waiting) => Ok(RebaseStepMessage { commit: waiting.commit, message }),
        None => Err(Error::Validation { reason: MESSAGE_NOT_TAKEN.to_owned() }.into()),
    }
}

async fn abort_rebase(
    target: &Target,
    keep_changes: bool,
    confirm_without_backup: bool,
) -> Result<Output, Failure> {
    let Some(pause) = paused(target, ABORT_COMMAND).await? else {
        let result = target
            .mutate(MutationOperation::AbortNativeRebase {
                keep_changes,
                confirm_without_backup,
                confirmed_unsaved_paths: Vec::new(),
            })
            .await?;
        expect_mutation!(&result, AbortNativeRebase(outcome), ABORT_COMMAND);
        let mut text = format!("{NATIVE_ABORT_TEXT} {}\n", outcome.commit_oid);
        if let Some(detail) = &outcome.stderr {
            text.push_str(detail);
            text.push('\n');
        }
        return Output::new(ABORT_COMMAND, &result, text);
    };
    let result = target.mutate(MutationOperation::AbortRebase { pause }).await?;
    expect_mutation!(&result, AbortRebase(recovery), ABORT_COMMAND);
    let text = views::rebase_abort(recovery);
    Output::new(ABORT_COMMAND, &result, text)
}

async fn skip_rebase(target: &Target) -> Result<Output, Failure> {
    if paused(target, SKIP_COMMAND).await?.is_some() {
        return Err(Error::Validation { reason: LEGACY_SKIP_UNSUPPORTED.to_owned() }.into());
    }
    let result = target.mutate(MutationOperation::SkipNativeRebase {}).await?;
    expect_mutation!(&result, SkipNativeRebase(outcome), SKIP_COMMAND);
    let text = format!("{NATIVE_SKIP_TEXT} {}\n", outcome.commit_oid);
    Output::new(SKIP_COMMAND, &result, text)
}

async fn recoveries(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::RebaseRecoveries {}).await?;
    expect_read!(&result, RebaseRecoveries(listing), RECOVERIES_COMMAND);
    let text = views::rebase_recoveries(listing);
    Output::new(RECOVERIES_COMMAND, &result, text)
}
