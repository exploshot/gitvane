use crate::parse_text;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::{Subcommand, ValueEnum};
use serde::Serialize;
use shared_errors::{BranchIntegrationRejection, Error, ErrorClass};
use shared_types::{
    BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationPreview,
    BranchIntegrationRequest, BranchIntegrationSession, ConflictResolution, MergeConflict,
};
use std::future::Future;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const PREVIEW_COMMAND: &str = "branch.integrate.preview";
const RUN_COMMAND: &str = "branch.integrate.run";
const SESSIONS_COMMAND: &str = "branch.integrate.sessions";
const MOVED_COMMAND: &str = "branch.integrate.moved";
const CONFLICTS_COMMAND: &str = "branch.integrate.conflicts";
const RESOLVE_COMMAND: &str = "branch.integrate.resolve";
const CONTINUE_MERGE_COMMAND: &str = "branch.integrate.continue-merge";
const ABORT_MERGE_COMMAND: &str = "branch.integrate.abort-merge";
const CONTINUE_REBASE_COMMAND: &str = "branch.integrate.continue-rebase";
const ABORT_REBASE_COMMAND: &str = "branch.integrate.abort-rebase";
const UNDO_COMMAND: &str = "branch.integrate.undo";
const UNDO_PREVIEW_COMMAND: &str = "branch.integrate.undo-preview";
const INVALID_SESSION: &str = "invalid branch integration session JSON";
const INVALID_RESOLUTIONS: &str = "invalid conflict resolutions JSON";
const REBASE_SESSION_REQUIRED: &str = "a paused rebase session is required";
const CONFIRM_REQUIRED: &str = "pass --confirm after inspecting the integration preview";
const DEFAULT_MOVED_OFFSET: u32 = 0;
const DEFAULT_MOVED_LIMIT: u32 = 100;
const EMPTY_SESSIONS: &str = "No branch integration sessions\n";
const EMPTY_CONFLICTS: &str = "No branch integration conflicts\n";
const SESSION_CONFLICTED: &str = " (conflicted)";
const SESSION_READY: &str = " (ready to continue)";
const SESSION_UNAVAILABLE: &str = " (unavailable)";
const NO_RESOLVED_PATHS: &str = "none";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IntegrationKind {
    FastForward,
    Merge,
    Rebase,
}

impl From<IntegrationKind> for BranchIntegrationOperation {
    fn from(value: IntegrationKind) -> Self {
        match value {
            IntegrationKind::FastForward => Self::FastForward,
            IntegrationKind::Merge => Self::Merge,
            IntegrationKind::Rebase => Self::Rebase,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum IntegrateCommand {
    #[command(about = "Preview target branches and integration choices")]
    Preview {
        #[arg(value_parser = parse_text, help = "Source branch or revision")]
        source_ref: String,
        #[arg(long, value_parser = parse_text, help = "Target branch or revision")]
        target_ref: Option<String>,
    },
    #[command(about = "Integrate a branch using the expected tips from a preview")]
    Run {
        #[arg(value_parser = parse_text, help = "Source branch or revision")]
        source_ref: String,
        #[arg(value_parser = parse_text, help = "Target branch or revision")]
        target_ref: String,
        #[arg(help = "Integration method to apply")]
        operation: IntegrationKind,
        #[arg(long, value_parser = parse_text, help = "Commit expected at the source ref")]
        expected_source_oid: String,
        #[arg(long, value_parser = parse_text, help = "Commit expected at the target ref")]
        expected_target_oid: String,
        #[arg(long, required = true, help = "Confirm the integration shown by preview")]
        confirm: bool,
    },
    #[command(about = "List paused branch integration sessions")]
    Sessions,
    #[command(about = "Page through commits moved by an integration preview")]
    Moved {
        #[arg(value_parser = parse_text, help = "Source commit to inspect")]
        source_oid: String,
        #[arg(value_parser = parse_text, help = "Target commit to inspect")]
        target_oid: String,
        #[arg(long, default_value_t = DEFAULT_MOVED_OFFSET, help = "Number of entries to skip")]
        offset: u32,
        #[arg(long, default_value_t = DEFAULT_MOVED_LIMIT, help = "Maximum number of entries to return")]
        limit: u32,
    },
    #[command(about = "Inspect conflicts in a listed integration session")]
    Conflicts {
        #[arg(long, value_parser = parse_text, help = "JSON description of the paused integration session")]
        session_json: String,
    },
    #[command(about = "Resolve conflicts in a listed integration session")]
    Resolve {
        #[arg(long, value_parser = parse_text, help = "JSON description of the paused integration session")]
        session_json: String,
        #[arg(long, value_parser = parse_text, help = "JSON conflict resolutions to apply")]
        resolutions_json: String,
    },
    #[command(about = "Continue a resolved branch integration merge")]
    ContinueMerge {
        #[arg(long, value_parser = parse_text, help = "JSON description of the paused integration session")]
        session_json: String,
    },
    #[command(about = "Abort a paused branch integration merge")]
    AbortMerge {
        #[arg(long, value_parser = parse_text, help = "JSON description of the paused integration session")]
        session_json: String,
    },
    #[command(about = "Continue a resolved branch integration rebase")]
    ContinueRebase {
        #[arg(long, value_parser = parse_text, help = "JSON description of the paused integration session")]
        session_json: String,
    },
    #[command(about = "Abort a paused branch integration rebase")]
    AbortRebase {
        #[arg(long, value_parser = parse_text, help = "JSON description of the paused integration session")]
        session_json: String,
    },
    #[command(about = "Undo an applied branch integration using its receipt")]
    Undo {
        #[arg(value_parser = parse_text, help = "Branch ref to change")]
        branch_ref: String,
        #[arg(value_parser = parse_text, help = "Current commit expected at the branch ref")]
        expected_current_oid: String,
        #[arg(value_parser = parse_text, help = "Previous commit to restore")]
        previous_oid: String,
        #[arg(long, required = true, help = "Confirm moving the branch back to its previous tip")]
        confirm: bool,
    },
    #[command(about = "Preview moving an integrated branch back to its previous tip")]
    UndoPreview {
        #[arg(value_parser = parse_text, help = "Branch ref to change")]
        branch_ref: String,
        #[arg(value_parser = parse_text, help = "Current commit expected at the branch ref")]
        expected_current_oid: String,
        #[arg(value_parser = parse_text, help = "Previous commit to restore")]
        previous_oid: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionReceipt {
    session: BranchIntegrationSession,
    state: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum SessionConflictState {
    Ready,
    Conflicted { remaining_conflicts: usize },
    Unavailable,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListedSession {
    #[serde(flatten)]
    session: BranchIntegrationSession,
    conflict_state: SessionConflictState,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResolutionReceipt {
    session: BranchIntegrationSession,
    resolved_paths: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UndoPreview {
    branch_ref: String,
    expected_current_oid: String,
    previous_oid: String,
}

pub async fn run(command: IntegrateCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        IntegrateCommand::Preview { source_ref, target_ref } => {
            preview(target, source_ref, target_ref).await
        }
        IntegrateCommand::Run {
            source_ref,
            target_ref,
            operation,
            expected_source_oid,
            expected_target_oid,
            confirm,
        } => {
            if !confirm {
                return Err(Error::Validation { reason: CONFIRM_REQUIRED.to_owned() }.into());
            }
            integrate(
                target,
                BranchIntegrationRequest {
                    source_ref,
                    target_ref,
                    expected_source_oid,
                    expected_target_oid,
                    operation: operation.into(),
                },
            )
            .await
        }
        IntegrateCommand::Sessions => sessions(target).await,
        IntegrateCommand::Moved { source_oid, target_oid, offset, limit } => {
            moved(target, source_oid, target_oid, offset, limit).await
        }
        IntegrateCommand::Conflicts { session_json } => {
            conflicts(target, current_session(target, &session_json).await?).await
        }
        IntegrateCommand::Resolve { session_json, resolutions_json } => {
            resolve(target, current_session(target, &session_json).await?, &resolutions_json).await
        }
        IntegrateCommand::ContinueMerge { session_json } => {
            continue_merge(target, current_session(target, &session_json).await?).await
        }
        IntegrateCommand::AbortMerge { session_json } => {
            abort_merge(target, current_session(target, &session_json).await?).await
        }
        IntegrateCommand::ContinueRebase { session_json } => {
            continue_rebase(target, current_session(target, &session_json).await?).await
        }
        IntegrateCommand::AbortRebase { session_json } => {
            abort_rebase(target, current_session(target, &session_json).await?).await
        }
        IntegrateCommand::Undo { branch_ref, expected_current_oid, previous_oid, confirm } => {
            if !confirm {
                return Err(Error::Validation { reason: CONFIRM_REQUIRED.to_owned() }.into());
            }
            undo(target, branch_ref, expected_current_oid, previous_oid).await
        }
        IntegrateCommand::UndoPreview { branch_ref, expected_current_oid, previous_oid } => {
            undo_preview(target, branch_ref, expected_current_oid, previous_oid).await
        }
    }
}

async fn preview(
    target: &Target,
    source_ref: String,
    target_ref: Option<String>,
) -> Result<Output, Failure> {
    let result =
        target.read(ReadOperation::PreviewBranchIntegration { source_ref, target_ref }).await?;
    let ReadResult::PreviewBranchIntegration(preview) = result else {
        return Err(result_mismatch(PREVIEW_COMMAND));
    };
    Output::new(PREVIEW_COMMAND, &preview, preview_text(&preview))
}

fn preview_text(preview: &BranchIntegrationPreview) -> String {
    let mut text = format!(
        "Integrate {} at {}\n",
        views::sanitize(&preview.source_ref),
        views::sanitize(&preview.source_oid)
    );
    for candidate in &preview.candidates {
        let merge = match &candidate.blocked_reason {
            Some(reason) => format!("blocked: {reason:?}"),
            None => "available".to_owned(),
        };
        let rebase = match &candidate.rebase_reason {
            Some(reason) => format!("blocked: {reason:?}"),
            None => "available".to_owned(),
        };
        text.push_str(&format!(
            "{} at {}: fast-forward {}, merge {}, rebase {} ({} source commits, {} target commits)\n",
            views::sanitize(&candidate.target_ref),
            views::sanitize(&candidate.target_oid),
            if candidate.fast_forward && candidate.blocked_reason.is_none() {
                "available"
            } else {
                "unavailable"
            },
            views::sanitize(&merge),
            views::sanitize(&rebase),
            candidate.source_commit_count,
            candidate.target_commit_count
        ));
    }
    text
}

async fn integrate(target: &Target, request: BranchIntegrationRequest) -> Result<Output, Failure> {
    let result = target.mutate(MutationOperation::IntegrateBranches { request }).await?;
    let MutationResult::IntegrateBranches(outcome) = result else {
        return Err(result_mismatch(RUN_COMMAND));
    };
    outcome_output(RUN_COMMAND, outcome)
}

async fn sessions(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::BranchIntegrationSessions {}).await?;
    let ReadResult::BranchIntegrationSessions(sessions) = result else {
        return Err(result_mismatch(SESSIONS_COMMAND));
    };
    session_listing_with(
        sessions,
        |session| async move { remaining_conflicts(target, &session).await },
    )
    .await
}

pub async fn session_listing_with<F, Fut>(
    sessions: Vec<BranchIntegrationSession>,
    mut conflict_read: F,
) -> Result<Output, Failure>
where
    F: FnMut(BranchIntegrationSession) -> Fut,
    Fut: Future<Output = Result<Vec<MergeConflict>, Failure>>,
{
    let mut text = String::new();
    let mut listed = Vec::with_capacity(sessions.len());
    for session in sessions {
        let conflict_state = if session.unavailable_reason.is_some() {
            SessionConflictState::Unavailable
        } else {
            match conflict_read(session.clone()).await {
                Ok(conflicts) if conflicts.is_empty() => SessionConflictState::Ready,
                Ok(conflicts) => {
                    SessionConflictState::Conflicted { remaining_conflicts: conflicts.len() }
                }
                Err(_) => SessionConflictState::Unavailable,
            }
        };
        text.push_str(&session_text(&session, &conflict_state));
        listed.push(ListedSession { session, conflict_state });
    }
    if listed.is_empty() {
        text.push_str(EMPTY_SESSIONS);
    }
    Output::new(SESSIONS_COMMAND, &listed, text)
}

fn session_text(
    session: &BranchIntegrationSession,
    conflict_state: &SessionConflictState,
) -> String {
    let suffix = match conflict_state {
        SessionConflictState::Ready => SESSION_READY,
        SessionConflictState::Conflicted { .. } => SESSION_CONFLICTED,
        SessionConflictState::Unavailable => SESSION_UNAVAILABLE,
    };
    format!(
        "{:?} {} into {} at {}{}\n",
        session.request.operation,
        views::sanitize(&session.request.source_ref),
        views::sanitize(&session.request.target_ref),
        views::sanitize(&session.worktree_path),
        suffix
    )
}

async fn current_session(target: &Target, json: &str) -> Result<BranchIntegrationSession, Failure> {
    let session: BranchIntegrationSession = serde_json::from_str(json)
        .map_err(|_| Error::Validation { reason: INVALID_SESSION.to_owned() })?;
    if session.unavailable_reason.is_some() {
        return Err(Error::RepositoryPathUnavailable {
            path: std::path::PathBuf::from(&session.worktree_path),
        }
        .into());
    }
    let result = target.read(ReadOperation::BranchIntegrationSessions {}).await?;
    let ReadResult::BranchIntegrationSessions(sessions) = result else {
        return Err(result_mismatch(SESSIONS_COMMAND));
    };
    sessions
        .into_iter()
        .find(|current| current == &session)
        .ok_or_else(|| stale(&session.request.target_ref))
}

async fn moved(
    target: &Target,
    source_oid: String,
    target_oid: String,
    offset: u32,
    limit: u32,
) -> Result<Output, Failure> {
    let result = target
        .read(ReadOperation::BranchIntegrationMovedCommits {
            source_oid,
            target_oid,
            offset,
            limit,
        })
        .await?;
    let ReadResult::BranchIntegrationMovedCommits(ids) = result else {
        return Err(result_mismatch(MOVED_COMMAND));
    };
    let text = if ids.is_empty() {
        "No moved commits\n".to_owned()
    } else {
        format!("{}\n", ids.iter().map(|id| views::sanitize(id)).collect::<Vec<_>>().join("\n"))
    };
    Output::new(MOVED_COMMAND, &ids, text)
}

async fn conflicts(target: &Target, session: BranchIntegrationSession) -> Result<Output, Failure> {
    let conflicts = remaining_conflicts(target, &session).await?;
    let text = conflicts_text(&conflicts);
    Output::new(CONFLICTS_COMMAND, &conflicts, text)
}

async fn remaining_conflicts(
    target: &Target,
    session: &BranchIntegrationSession,
) -> Result<Vec<MergeConflict>, Failure> {
    let result = target
        .read(ReadOperation::BranchIntegrationConflicts {
            source_worktree_path: session.source_worktree_path.clone(),
            worktree_path: session.worktree_path.clone(),
            request: session.request.clone(),
            pause: session.pause.clone(),
        })
        .await?;
    let ReadResult::BranchIntegrationConflicts(conflicts) = result else {
        return Err(result_mismatch(CONFLICTS_COMMAND));
    };
    Ok(conflicts)
}

fn conflicts_text(conflicts: &[MergeConflict]) -> String {
    if conflicts.is_empty() {
        return EMPTY_CONFLICTS.to_owned();
    }
    conflicts
        .iter()
        .map(|conflict| {
            format!("{}: {} hunks\n", views::sanitize(&conflict.path), conflict.hunks.len())
        })
        .collect::<Vec<_>>()
        .join("")
}

async fn resolve(
    target: &Target,
    session: BranchIntegrationSession,
    json: &str,
) -> Result<Output, Failure> {
    let resolutions: Vec<ConflictResolution> = serde_json::from_str(json)
        .map_err(|_| Error::Validation { reason: INVALID_RESOLUTIONS.to_owned() })?;
    let resolved_paths: Vec<String> = resolutions.iter().map(|item| item.path.clone()).collect();
    let result = target
        .mutate(MutationOperation::ResolveBranchIntegrationConflicts {
            source_worktree_path: session.source_worktree_path.clone(),
            worktree_path: session.worktree_path.clone(),
            request: session.request.clone(),
            pause: session.pause.clone(),
            resolutions,
        })
        .await?;
    let MutationResult::ResolveBranchIntegrationConflicts(()) = result else {
        return Err(result_mismatch(RESOLVE_COMMAND));
    };
    let text = format!(
        "Resolved paths: {}\n",
        if resolved_paths.is_empty() {
            NO_RESOLVED_PATHS.to_owned()
        } else {
            resolved_paths.iter().map(|path| views::sanitize(path)).collect::<Vec<_>>().join(", ")
        }
    );
    let receipt = ResolutionReceipt { session, resolved_paths };
    Output::new(RESOLVE_COMMAND, &receipt, text)
}

async fn undo_preview(
    target: &Target,
    branch_ref: String,
    expected_current_oid: String,
    previous_oid: String,
) -> Result<Output, Failure> {
    let result = target
        .read(ReadOperation::PreviewBranchIntegrationUndo {
            branch_ref: branch_ref.clone(),
            expected_current_oid: expected_current_oid.clone(),
            previous_oid: previous_oid.clone(),
        })
        .await?;
    let ReadResult::PreviewBranchIntegrationUndo(()) = result else {
        return Err(result_mismatch(UNDO_PREVIEW_COMMAND));
    };
    let text = format!(
        "Undo integration on {}: {} -> {}\n",
        views::sanitize(&branch_ref),
        views::sanitize(&expected_current_oid),
        views::sanitize(&previous_oid)
    );
    Output::new(
        UNDO_PREVIEW_COMMAND,
        &UndoPreview { branch_ref, expected_current_oid, previous_oid },
        text,
    )
}

async fn continue_merge(
    target: &Target,
    session: BranchIntegrationSession,
) -> Result<Output, Failure> {
    let result = target
        .mutate(MutationOperation::ContinueBranchIntegrationMerge {
            worktree_path: session.worktree_path,
            request: session.request,
        })
        .await?;
    let MutationResult::ContinueBranchIntegrationMerge(outcome) = result else {
        return Err(result_mismatch(CONTINUE_MERGE_COMMAND));
    };
    outcome_output(CONTINUE_MERGE_COMMAND, outcome)
}

async fn abort_merge(
    target: &Target,
    session: BranchIntegrationSession,
) -> Result<Output, Failure> {
    let result = target
        .mutate(MutationOperation::AbortBranchIntegrationMerge {
            worktree_path: session.worktree_path.clone(),
            request: session.request.clone(),
        })
        .await?;
    let MutationResult::AbortBranchIntegrationMerge(()) = result else {
        return Err(result_mismatch(ABORT_MERGE_COMMAND));
    };
    Output::new(
        ABORT_MERGE_COMMAND,
        &SessionReceipt { session, state: "aborted" },
        "Branch integration merge aborted\n".to_owned(),
    )
}

fn rebase_parts(
    session: &BranchIntegrationSession,
) -> Result<(String, shared_types::RebasePause), Failure> {
    match (&session.source_worktree_path, &session.pause) {
        (Some(path), Some(pause)) => Ok((path.clone(), pause.clone())),
        _ => Err(Error::Validation { reason: REBASE_SESSION_REQUIRED.to_owned() }.into()),
    }
}

async fn continue_rebase(
    target: &Target,
    session: BranchIntegrationSession,
) -> Result<Output, Failure> {
    let (source_worktree_path, pause) = rebase_parts(&session)?;
    let result = target
        .mutate(MutationOperation::ContinueBranchIntegrationRebase {
            source_worktree_path,
            request: session.request,
            pause,
        })
        .await?;
    let MutationResult::ContinueBranchIntegrationRebase(outcome) = result else {
        return Err(result_mismatch(CONTINUE_REBASE_COMMAND));
    };
    outcome_output(CONTINUE_REBASE_COMMAND, outcome)
}

async fn abort_rebase(
    target: &Target,
    session: BranchIntegrationSession,
) -> Result<Output, Failure> {
    let (source_worktree_path, pause) = rebase_parts(&session)?;
    let result = target
        .mutate(MutationOperation::AbortBranchIntegrationRebase {
            source_worktree_path,
            request: session.request.clone(),
            pause,
        })
        .await?;
    let MutationResult::AbortBranchIntegrationRebase(()) = result else {
        return Err(result_mismatch(ABORT_REBASE_COMMAND));
    };
    Output::new(
        ABORT_REBASE_COMMAND,
        &SessionReceipt { session, state: "aborted" },
        "Branch integration rebase aborted\n".to_owned(),
    )
}

async fn undo(
    target: &Target,
    branch_ref: String,
    expected_current_oid: String,
    previous_oid: String,
) -> Result<Output, Failure> {
    let result = target
        .mutate(MutationOperation::UndoBranchIntegration {
            branch_ref,
            expected_current_oid,
            previous_oid,
        })
        .await?;
    let MutationResult::UndoBranchIntegration(outcome) = result else {
        return Err(result_mismatch(UNDO_COMMAND));
    };
    outcome_output(UNDO_COMMAND, outcome)
}

fn outcome_output(
    command: &'static str,
    outcome: BranchIntegrationOutcome,
) -> Result<Output, Failure> {
    let text = match &outcome {
        BranchIntegrationOutcome::Applied {
            branch_ref,
            previous_oid,
            result_oid,
            moved_commits,
            ..
        } => format!(
            "Integrated {}: {} -> {} ({} moved commits)\n",
            views::sanitize(branch_ref),
            views::sanitize(previous_oid),
            views::sanitize(result_oid),
            moved_commits
        ),
        BranchIntegrationOutcome::Conflicted { worktree_path, paths, pause, .. } => format!(
            "Integration paused at {}: {} conflicts{}\n",
            views::sanitize(worktree_path),
            paths.len(),
            if pause.is_some() { " (rebase paused)" } else { " (merge paused)" }
        ),
        BranchIntegrationOutcome::Undone { branch_ref, previous_oid, result_oid } => format!(
            "Restored {}: {} -> {}\n",
            views::sanitize(branch_ref),
            views::sanitize(previous_oid),
            views::sanitize(result_oid)
        ),
    };
    let output = Output::new(command, &outcome, text)?;
    if matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }) {
        Ok(output.with_exit_class(ErrorClass::Conflict))
    } else {
        Ok(output)
    }
}

fn stale(branch_ref: &str) -> Failure {
    Error::BranchIntegration {
        reason: BranchIntegrationRejection::Stale { branch_ref: branch_ref.to_owned() },
    }
    .into()
}
