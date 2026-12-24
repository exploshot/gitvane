use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views::{sanitize, short_sha};
use clap::{Args, Subcommand};
use shared_errors::{BisectRejection, Error, ErrorClass};
use shared_types::bisect::{BisectOrigin, BisectPhase, BisectRequest, BisectState, BisectVerdict};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const START: &str = "bisect.start";
const LOG: &str = "bisect.log";
const STOP: &str = "bisect.stop";
const STOP_NOTICE: &str = "Ignored build output in our own worktree folder is deleted; a bisect started elsewhere is only ended and its folder stays.\n";
const SELECT_WORKTREE: &str = "Select a bisect with --worktree";
const STOP_CONSENT: &str = "Stopping a bisect requires --yes";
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
