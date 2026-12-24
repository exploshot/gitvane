use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views::{sanitize, short_sha};
use clap::{Args, Subcommand};
use shared_errors::{BisectRejection, Error, ErrorClass};
use shared_types::bisect::{BisectOrigin, BisectPhase, BisectRequest, BisectState, BisectVerdict};
use tokio::sync::watch;
use workspace_runtime::bisect_run::{
    self, BisectRunAdmission, BisectRunClassification, BisectRunStepResult, BisectRunStop,
};
use workspace_runtime::flow_execution::FlowProgress;
use workspace_runtime::local_checks::repository_check_guest;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const START: &str = "bisect.start";
const LOG: &str = "bisect.log";
const STOP: &str = "bisect.stop";
const RUN: &str = "bisect.run";
const STOP_NOTICE: &str = "Ignored build output in our own worktree folder is deleted; a bisect started elsewhere is only ended and its folder stays.\n";
const SELECT_WORKTREE: &str = "Select a bisect with --worktree";
const STOP_CONSENT: &str = "Stopping a bisect requires --yes";
const RUN_CONSENT: &str = "Running a command for each tested commit requires --yes";
const RUN_AGENTS_REFUSED: &str = "bisect.run is withheld from agents";
const RUN_CANCELLED_EXIT_CODE: u8 = 130;
const RUN_COMMAND_REQUIRED: &str = "a command is required after --";
const RUN_GUEST_UNAVAILABLE: &str = "the repository's run method is unavailable";
const RUN_PAUSED_TEXT: &str = "Paused: the commit under test needs confirmation before an automatic run continues; confirm it, then run again.\n";
const RUN_CANCELLED_TEXT: &str = "Cancelled; nothing further was marked.\n";
const SAVED_NOTICE: &str = "Local changes that could be saved: see gv discard list.\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BisectCommand {
    #[command(about = "Preview or start a bisect in a new worktree")]
    Start {
        #[arg(long, value_parser = crate::parse_text, help = "Known good revision")]
        good: String,
        #[arg(long, value_parser = crate::parse_text, help = "Known bad revision")]
        bad: String,
        #[arg(long, help = "Follow only first parents")]
        first_parent: bool,
        #[arg(long, help = "Show the plan without starting")]
        preview: bool,
        #[arg(long, help = "Confirm starting through MCP")]
        yes: bool,
        #[arg(last = true, value_name = "PATH", value_parser = crate::parse_text, help = "Limit the search to these paths")]
        paths: Vec<String>,
    },
    #[command(about = "Mark the current commit good")]
    Good(BisectStep),
    #[command(about = "Mark the current commit bad")]
    Bad(BisectStep),
    #[command(about = "Skip the current commit")]
    Skip(BisectStep),
    #[command(about = "Go to the next commit to test")]
    Next(BisectStep),
    #[command(about = "Show bisect state, marks and result")]
    Log(BisectSelection),
    #[command(about = "End the bisect and remove our own worktree", after_help = STOP_NOTICE)]
    Stop {
        #[command(flatten)]
        selection: BisectSelection,
        #[arg(long, help = "Back up local changes before removing our own worktree")]
        force: bool,
        #[arg(long, help = "Also remove files that are too large to back up")]
        confirm_without_backup: bool,
        #[arg(long, help = STOP_CONSENT)]
        yes: bool,
    },
    #[command(about = "Run a command for each tested commit and mark it automatically")]
    Run {
        #[command(flatten)]
        selection: BisectSelection,
        #[arg(long, help = "Maximum seconds for each run of the command")]
        timeout_secs: u64,
        #[arg(long, help = RUN_CONSENT)]
        yes: bool,
        #[arg(last = true, num_args = 1.., help = "One word is a shell line; several words are literal, separate arguments with no expansion or splitting")]
        command: Vec<String>,
    },
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct BisectSelection {
    #[arg(long, value_name = "PATH", value_parser = crate::parse_text, help = "Worktree holding the bisect")]
    worktree: Option<String>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct BisectStep {
    #[command(flatten)]
    selection: BisectSelection,
    #[arg(long, help = "Confirm marking or advancing through MCP")]
    yes: bool,
}

pub async fn run(command: BisectCommand, target: &Target, mcp: bool) -> Result<Output, Failure> {
    let (selection, verdict, name) = match command {
        BisectCommand::Start { good, bad, first_parent, preview, paths, yes } => {
            if mcp && !preview {
                super::git::confirmed(yes)?;
            }
            let request = BisectRequest { good, bad, first_parent, paths };
            if preview {
                let plan = target
                    .read(ReadOperation::PreviewBisect { request })
                    .await?
                    .into_preview_bisect()?;
                let text = format!(
                    "{}\nTest {}\n{} commits; steps left: {}\n{STOP_NOTICE}",
                    sanitize(&plan.worktree_path),
                    short_sha(&sanitize(&plan.first_commit)),
                    plan.commits,
                    plan.steps.map_or("unknown".to_owned(), |steps| steps.to_string())
                );
                return Output::new(START, &plan, text);
            }
            let state = target
                .mutate(MutationOperation::StartBisect { request })
                .await?
                .into_start_bisect()?;
            return state_output(START, &state);
        }
        BisectCommand::Log(selection) => return log(target, selection).await,
        BisectCommand::Stop { selection, force, confirm_without_backup, yes } => {
            if !yes {
                return Err(Failure::Host {
                    code: "bisect_stop_confirmation_required".to_owned(),
                    class: ErrorClass::Refused,
                    message: STOP_CONSENT.to_owned(),
                });
            }
            let states = target.read(ReadOperation::BisectStates {}).await?.into_bisect_states()?;
            let state = select(target, &states, selection)?;
            readable(state)?;
            return stop(target, state, force, confirm_without_backup).await;
        }
        BisectCommand::Run { selection, timeout_secs, yes, command } => {
            return run_automatic(target, mcp, selection, timeout_secs, yes, command).await;
        }
        BisectCommand::Good(args) => (args, BisectVerdict::Good, "bisect.good"),
        BisectCommand::Bad(args) => (args, BisectVerdict::Bad, "bisect.bad"),
        BisectCommand::Skip(args) => (args, BisectVerdict::Skip, "bisect.skip"),
        BisectCommand::Next(args) => (args, BisectVerdict::Next, "bisect.next"),
    };
    if mcp {
        super::git::confirmed(selection.yes)?;
    }
    let states = target.read(ReadOperation::BisectStates {}).await?.into_bisect_states()?;
    let state = select(target, &states, selection.selection)?;
    readable(state)?;
    if matches!(state.phase, BisectPhase::WithoutCheckout) {
        return Err(Error::Bisect { reason: BisectRejection::WithoutCheckout }.into());
    }
    let expected_commit_oid =
        state.current.clone().ok_or(Error::Bisect { reason: BisectRejection::CommitMoved })?;
    let operation = MutationOperation::StepBisect {
        worktree_path: state.worktree_path.clone(),
        expected_commit_oid,
        verdict,
    };
    let state = target.mutate(operation).await?.into_step_bisect()?;
    state_output(name, &state)
}

fn not_running() -> Failure {
    Error::Bisect { reason: BisectRejection::NotRunning }.into()
}

fn select<'a>(
    target: &Target,
    states: &'a [BisectState],
    selection: BisectSelection,
) -> Result<&'a BisectState, Failure> {
    if let Some(path) = selection.worktree {
        let path = target.worktree_read_path_argument(&path)?;
        return states.iter().find(|state| state.worktree_path == path).ok_or_else(not_running);
    }
    let current_path = target.repository_path()?;
    if let Some(current) = states.iter().find(|state| state.worktree_path == current_path) {
        return Ok(current);
    }
    match states {
        [] => Err(not_running()),
        [state] => Ok(state),
        _ => Err(Error::Validation {
            reason: format!(
                "{SELECT_WORKTREE}:\n{}",
                states
                    .iter()
                    .map(|state| sanitize(&state.worktree_path))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        }
        .into()),
    }
}

fn readable(state: &BisectState) -> Result<(), Failure> {
    if let BisectPhase::Unreadable { detail } = &state.phase {
        return Err(Error::Bisect {
            reason: BisectRejection::Git {
                detail: format!("{}: {}", sanitize(&state.worktree_path), sanitize(detail)),
            },
        }
        .into());
    }
    Ok(())
}

async fn log(target: &Target, selection: BisectSelection) -> Result<Output, Failure> {
    let states = target.read(ReadOperation::BisectStates {}).await?.into_bisect_states()?;
    let selected = match select(target, &states, selection) {
        Ok(state) => state,
        Err(error) if error.class() == ErrorClass::InvalidInput => {
            let text =
                format!("{SELECT_WORKTREE}\n{}", states.iter().map(render).collect::<String>());
            return Ok(Output::new(LOG, &states, text)?.with_exit_class(ErrorClass::InvalidInput));
        }
        Err(error) => return Err(error),
    };
    let shown: Vec<_> = states
        .iter()
        .filter(|state| {
            state.worktree_path == selected.worktree_path
                || matches!(state.phase, BisectPhase::Unreadable { .. })
        })
        .collect();
    let text = shown.iter().map(|state| render(state)).collect::<String>();
    let output = Output::new(LOG, &shown, text)?;
    Ok(if shown.iter().any(|state| conflict(state)) {
        output.with_exit_class(ErrorClass::Conflict)
    } else {
        output
    })
}

fn conflict(state: &BisectState) -> bool {
    matches!(state.phase, BisectPhase::Ambiguous | BisectPhase::FixedSince { .. })
}

fn state_output(name: &'static str, state: &BisectState) -> Result<Output, Failure> {
    let output = Output::new(name, state, render(state))?;
    Ok(if conflict(state) { output.with_exit_class(ErrorClass::Conflict) } else { output })
}

fn render(state: &BisectState) -> String {
    let mut text = format!("{}\n", sanitize(&state.worktree_path));
    if let Some(current) = &state.current {
        text.push_str(&format!("Test {}\n", short_sha(&sanitize(current))));
    }
    if let Some(steps) = state.steps_left {
        text.push_str(&format!("Steps left: {steps}\n"));
    }
    for mark in &state.marks {
        text.push_str(&format!("{:?} {}\n", mark.verdict, short_sha(&sanitize(&mark.commit_oid))));
    }
    let result = match &state.phase {
        BisectPhase::Testing => "Testing".to_owned(),
        BisectPhase::NeedsGood => "Needs a good commit".to_owned(),
        BisectPhase::NeedsBad => "Needs a bad commit".to_owned(),
        BisectPhase::OffCommit => "HEAD moved; use bisect next".to_owned(),
        BisectPhase::Found { commit } => format!("First bad commit: {commit}"),
        BisectPhase::Ambiguous => "Only skipped candidates remain".to_owned(),
        BisectPhase::FixedSince { merge_base } => {
            format!("Merge base is already bad: {merge_base}")
        }
        BisectPhase::Leftover => "Leftover worktree; use bisect stop".to_owned(),
        BisectPhase::WithoutCheckout => "Without checkout; read-only".to_owned(),
        BisectPhase::Unreadable { detail } => format!("Unreadable: {detail}"),
    };
    text.push_str(&format!("Result: {}\n", sanitize(&result)));
    if matches!(state.phase, BisectPhase::Ambiguous) {
        for candidate in &state.candidates {
            text.push_str(&format!("{}\n", sanitize(candidate)));
        }
    }
    text
}

async fn stop(
    target: &Target,
    state: &BisectState,
    force: bool,
    confirm_without_backup: bool,
) -> Result<Output, Failure> {
    let path = &state.worktree_path;
    let unsaved = if state.origin == BisectOrigin::Own {
        target
            .read(ReadOperation::WorktreeState { worktree_path: path.clone() })
            .await?
            .into_get_worktree_state()?
            .status
            .entries
    } else {
        Vec::new()
    };
    if !(force || confirm_without_backup || unsaved.is_empty()) {
        let paths: Vec<_> = unsaved
            .into_iter()
            .flat_map(|entry| std::iter::once(entry.path).chain(entry.orig_path))
            .collect();
        return Err(Error::Bisect {
            reason: BisectRejection::LocalChanges { total: paths.len(), paths },
        }
        .into());
    }
    let removed = target
        .mutate(MutationOperation::StopBisect {
            worktree_path: path.clone(),
            force,
            confirm_without_backup,
            confirmed_unsaved_paths: Vec::new(),
        })
        .await?
        .into_stop_bisect()?;
    let mut text = format!("Stopped {}\n{STOP_NOTICE}", sanitize(path));
    if !unsaved.is_empty() {
        text.push_str(SAVED_NOTICE);
    }
    Output::new(STOP, &removed, text)
}

struct RunProgress {
    cancellation: watch::Receiver<bool>,
}

impl FlowProgress for RunProgress {
    fn cancel_requested(&self) -> bool {
        *self.cancellation.borrow() || self.cancellation.has_changed().is_err()
    }

    fn cancelled<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let mut cancellation = self.cancellation.clone();
            loop {
                if *cancellation.borrow_and_update() {
                    return;
                }
                if cancellation.changed().await.is_err() {
                    return;
                }
            }
        })
    }

    fn persist<'a>(
        &'a self,
        _execution: &'a shared_types::flow::FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

async fn run_automatic(
    target: &Target,
    mcp: bool,
    selection: BisectSelection,
    timeout_secs: u64,
    yes: bool,
    command: Vec<String>,
) -> Result<Output, Failure> {
    if mcp {
        return Err(Error::Validation { reason: RUN_AGENTS_REFUSED.to_owned() }.into());
    }
    if !yes {
        return Err(Failure::Host {
            code: "bisect_run_confirmation_required".to_owned(),
            class: ErrorClass::Refused,
            message: RUN_CONSENT.to_owned(),
        });
    }
    let command = match command.as_slice() {
        [] => String::new(),
        [line] => line.clone(),
        words => words
            .iter()
            .map(|word| format!("'{}'", word.replace('\'', "'\"'\"'")))
            .collect::<Vec<_>>()
            .join(" "),
    };
    if command.trim().is_empty() {
        return Err(Error::Validation { reason: RUN_COMMAND_REQUIRED.to_owned() }.into());
    }
    let local = target.local()?;
    let states = target.read(ReadOperation::BisectStates {}).await?.into_bisect_states()?;
    let mut state = select(target, &states, selection)?.clone();
    readable(&state)?;
    let repository_path = target.repository_path()?.to_owned();
    git_engine::validate_bisect_run_worktree(&repository_path, &state.worktree_path, None)?;
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let common = local.common_directory().to_path_buf();
    let guest =
        repository_check_guest(&sql, &common, gitvane_core::flow_start::installed_worker_backend)?;
    let Some(guest) = guest else {
        return Err(Error::Validation { reason: RUN_GUEST_UNAVAILABLE.to_owned() }.into());
    };
    for bad in state.bad.clone() {
        if let BisectRunAdmission::Paused =
            bisect_run::admit_run_commit(guest.as_ref(), &repository_path, &bad)?
        {
            return paused_output(&state);
        }
    }
    let mut signal = Box::pin(tokio::signal::ctrl_c());
    while matches!(state.phase, BisectPhase::Testing) {
        if cancellation_received(&mut signal).await? {
            return cancelled_output(&state);
        }
        let Some(current) = state.current.clone() else {
            return Err(Error::Bisect { reason: BisectRejection::CommitMoved }.into());
        };
        let (cancellation_tx, cancellation_rx) = watch::channel(false);
        let progress = Arc::new(RunProgress { cancellation: cancellation_rx });
        let mut step_future = Box::pin(bisect_run::step(
            guest.as_ref(),
            &repository_path,
            &state.worktree_path,
            &current,
            &command,
            timeout_secs,
            Some(progress),
        ));
        let mut cancelled = false;
        let outcome = tokio::select! {
            biased;
            result = &mut signal => {
                result.map_err(|error| Error::Ipc { detail: error.to_string() })?;
                cancellation_tx.send_replace(true);
                cancelled = true;
                (&mut step_future).await?
            }
            outcome = &mut step_future => outcome?,
        };
        drop(step_future);
        if cancelled || cancellation_received(&mut signal).await? {
            return cancelled_output(&state);
        }
        match outcome {
            BisectRunStepResult::Paused => return paused_output(&state),
            BisectRunStepResult::Cancelled => return cancelled_output(&state),
            BisectRunStepResult::Ran(outcome) => match outcome.classification {
                BisectRunClassification::Stop(reason) => {
                    return stopped_output(&state, reason, &outcome.output_excerpt);
                }
                BisectRunClassification::Mark(verdict) => {
                    state = target
                        .mutate(MutationOperation::StepBisect {
                            worktree_path: state.worktree_path.clone(),
                            expected_commit_oid: current,
                            verdict,
                        })
                        .await?
                        .into_step_bisect()?;
                }
            },
        }
    }
    if cancellation_received(&mut signal).await? {
        return cancelled_output(&state);
    }
    state_output(RUN, &state)
}

async fn cancellation_received<F>(signal: &mut Pin<Box<F>>) -> Result<bool, Error>
where
    F: Future<Output = std::io::Result<()>>,
{
    tokio::select! {
        biased;
        result = signal => {
            result.map_err(|error| Error::Ipc { detail: error.to_string() })?;
            Ok(true)
        }
        () = std::future::ready(()) => Ok(false),
    }
}

fn paused_output(state: &BisectState) -> Result<Output, Failure> {
    Ok(Output::new(RUN, state, format!("{}\n{RUN_PAUSED_TEXT}", sanitize(&state.worktree_path)))?
        .with_exit_class(ErrorClass::Refused))
}

fn cancelled_output(state: &BisectState) -> Result<Output, Failure> {
    Ok(Output::new(
        RUN,
        state,
        format!("{}\n{RUN_CANCELLED_TEXT}", sanitize(&state.worktree_path)),
    )?
    .with_exit_status(RUN_CANCELLED_EXIT_CODE))
}

#[derive(serde::Serialize)]
struct BisectRunStopped<'a> {
    state: &'a BisectState,
    reason: &'a BisectRunStop,
}

fn stopped_output(
    state: &BisectState,
    reason: BisectRunStop,
    output_excerpt: &str,
) -> Result<Output, Failure> {
    let message = match &reason {
        BisectRunStop::CommandNotRunnable { exit_code } => {
            format!("the command cannot be run (exit {exit_code})")
        }
        BisectRunStop::ExitCode { exit_code } => format!("the command exited {exit_code}"),
        BisectRunStop::Signal { signal } => format!("the command was killed by signal {signal}"),
        BisectRunStop::TimedOut => "the command timed out".to_owned(),
        BisectRunStop::StartFailed { reason } => {
            format!("the command could not start: {}", sanitize(reason))
        }
    };
    let mut text =
        format!("{}\nStopped: {message}; nothing was marked.\n", sanitize(&state.worktree_path));
    if !output_excerpt.is_empty() {
        text.push_str(&format!("{}\n", sanitize(output_excerpt)));
    }
    Ok(Output::new(RUN, &BisectRunStopped { state, reason: &reason }, text)?
        .with_exit_class(ErrorClass::Conflict))
}
