use shared_types::agent_bus::{BusConversationEntry, BusProvenance, PHONE_PRINCIPAL_PREFIX};
use shared_types::agent_history::AgentRunDetail;
use shared_types::agent_run_changes::{AgentRunChangedCommit, AgentRunChangedFile};
use shared_types::agent_runtime::{AgentRunStep, IsolationClass};
use shared_types::agent_tooling::{ToolCallRecord, ToolDecision};
use shared_types::{RunState, RunStepKind, RunStepState};
use workspace_runtime::{ReadableKind, ReadableLine};

use super::agent_runs::{failure_line, internal_phase, step_kind_label};
use super::flow_runs::{MILLIS_PER_SECOND, elapsed_label};
use crate::copy;
use crate::messages::escape_control;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Prepared,
    Refused,
    ToolCall { refused: bool },
    Message,
    Command { succeeded: Option<bool> },
    File,
    Commit,
    StepFailed,
    Finished,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    pub kind: ActivityKind,
    pub at_ms: Option<i64>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AgentWork<'a> {
    pub commits: &'a [AgentRunChangedCommit],
    pub files: &'a [AgentRunChangedFile],
    pub total_files: u64,
    pub commands: &'a [ReadableLine],
}

fn command_rows(commands: &[ReadableLine]) -> impl Iterator<Item = ActivityRow> + '_ {
    commands.iter().filter_map(|line| match line.kind {
        ReadableKind::Command { succeeded } => Some(ActivityRow {
            kind: ActivityKind::Command { succeeded },
            at_ms: None,
            text: copy::agent_activity_command(&line.text, succeeded),
        }),
        ReadableKind::Text | ReadableKind::File | ReadableKind::Tool => None,
    })
}

fn uncommitted_file_rows<'a>(
    worked: &AgentWork<'a>,
) -> impl Iterator<Item = ActivityRow> + use<'a> {
    let commits = worked.commits;
    let committed = |file: &AgentRunChangedFile| {
        commits.iter().any(|commit| commit.files.iter().any(|known| known.path == file.path))
    };
    let left: Vec<&AgentRunChangedFile> =
        worked.files.iter().filter(|file| !committed(file)).collect();
    let covered = (worked.files.len() - left.len()) as u64;
    file_rows(left, worked.total_files.saturating_sub(covered), None)
}

fn file_rows<'a>(
    files: Vec<&'a AgentRunChangedFile>,
    total: u64,
    at_ms: Option<i64>,
) -> impl Iterator<Item = ActivityRow> + use<'a> {
    let listed = files.len().min(theme::AGENT_ACTIVITY_MAX_ENTRIES) as u64;
    let shown = files.into_iter().take(theme::AGENT_ACTIVITY_MAX_ENTRIES).map(|file| {
        let counts = file.added.zip(file.removed);
        copy::agent_activity_file(&escape_control(&file.path), counts)
    });
    let hidden = total.saturating_sub(listed);
    let more = (hidden > 0).then(|| copy::agent_changes_more(hidden));
    shown.chain(more).map(move |text| ActivityRow { kind: ActivityKind::File, at_ms, text })
}

pub fn bus_sender(entry: &BusConversationEntry) -> String {
    let message = &entry.message;
    let from_human = message.provenance == BusProvenance::Human;
    match message.sender.0.strip_prefix(PHONE_PRINCIPAL_PREFIX) {
        Some(fingerprint) if from_human => copy::agent_bus_from_phone(fingerprint),
        _ if from_human => copy::AGENT_BUS_FROM_YOU.to_owned(),
        _ => escape_control(&message.sender.0),
    }
}

fn preparation(step: &AgentRunStep) -> bool {
    matches!(
        step.kind,
        RunStepKind::Admission | RunStepKind::WorktreeCreate | RunStepKind::RunnerStart
    )
}

fn prepared_row(detail: &AgentRunDetail) -> Option<ActivityRow> {
    let attempt = detail
        .steps
        .iter()
        .filter(|step| step.kind == RunStepKind::RunnerStart)
        .map(|step| step.attempt.value())
        .max()?;
    let steps = || {
        detail.steps.iter().filter(move |step| {
            preparation(step)
                && step.attempt.value() == attempt
                && step.run_state != RunState::Queued
        })
    };
    let runner_started = steps()
        .any(|step| step.kind == RunStepKind::RunnerStart && step.state == RunStepState::Succeeded);
    if !runner_started || steps().any(|step| step.state == RunStepState::Failed) {
        return None;
    }
    let started = steps().map(|step| step.started_at_ms).min()?;
    let finished = steps().filter_map(|step| step.finished_at_ms).max()?;
    let seconds = finished.saturating_sub(started).max(0) / MILLIS_PER_SECOND;
    let machine = detail.run.actual_isolation == Some(IsolationClass::MicroVm);
    Some(ActivityRow {
        kind: ActivityKind::Prepared,
        at_ms: Some(started),
        text: copy::agent_activity_prepared(machine, (seconds > 0).then(|| elapsed_label(seconds))),
    })
}

fn refused_row(detail: &AgentRunDetail) -> Option<ActivityRow> {
    let count = refused_count(detail);
    (count > 0).then(|| ActivityRow {
        kind: ActivityKind::Refused,
        at_ms: detail.egress_denials.iter().map(|denial| denial.first_seen_at_ms).min(),
        text: copy::agent_activity_refused(count),
    })
}

fn refused_count(detail: &AgentRunDetail) -> u64 {
    detail
        .egress_denials
        .iter()
        .map(|denial| denial.count)
        .fold(detail.egress_denial_overflow, u64::saturating_add)
}

fn tool_rows<'a>(
    calls: impl IntoIterator<Item = &'a ToolCallRecord>,
    at_ms: Option<i64>,
) -> Vec<ActivityRow> {
    let mut grouped: Vec<(String, bool, usize)> = Vec::new();
    for call in calls {
        if call.decision() == ToolDecision::Attempted {
            continue;
        }
        let name = escape_control(call.tool());
        let refused = matches!(
            call.decision(),
            ToolDecision::Denied { .. }
                | ToolDecision::AuthorizationFailed
                | ToolDecision::Answered { approved: false, .. }
        );
        match grouped.iter_mut().find(|row| row.0 == name && row.1 == refused) {
            Some(row) => row.2 += 1,
            None => grouped.push((name, refused, 1)),
        }
    }
    grouped
        .into_iter()
        .map(|(name, refused, count)| ActivityRow {
            kind: ActivityKind::ToolCall { refused },
            at_ms,
            text: copy::agent_activity_tool(&name, refused, count),
        })
        .collect()
}

fn end_row(detail: &AgentRunDetail) -> Option<ActivityRow> {
    let run = &detail.run;
    let (kind, text) = match run.state {
        RunState::Idle | RunState::Completed => {
            (ActivityKind::Finished, copy::AGENT_RUN_GROUP_FINISHED.to_owned())
        }
        RunState::Failed | RunState::RecoveryBlocked => (
            ActivityKind::Failed,
            run.failure
                .as_ref()
                .map_or_else(|| copy::AGENT_PAGE_FAILED.as_str().to_owned(), failure_line),
        ),
        RunState::Cancelled => (ActivityKind::Stopped, copy::AGENT_RUN_TAIL_STOPPED.to_owned()),
        _ => return None,
    };
    Some(ActivityRow { kind, at_ms: Some(run.updated_at_ms), text })
}

pub fn activity_rows<'a>(
    detail: &AgentRunDetail,
    calls: impl IntoIterator<Item = &'a ToolCallRecord>,
    messages: impl IntoIterator<Item = &'a BusConversationEntry>,
    worked: &AgentWork<'_>,
) -> Vec<ActivityRow> {
    let working = detail
        .steps
        .iter()
        .find(|step| step.kind == RunStepKind::Execution)
        .map(|step| step.started_at_ms);
    let failed = detail
        .steps
        .iter()
        .filter(|step| step.state == RunStepState::Failed)
        .filter(|step| step.kind != RunStepKind::EgressDenied && !internal_phase(step.kind))
        .map(|step| ActivityRow {
            kind: ActivityKind::StepFailed,
            at_ms: Some(step.started_at_ms),
            text: copy::agent_activity_step_failed(step_kind_label(step.kind).as_str()),
        });
    let said = messages.into_iter().map(|entry| ActivityRow {
        kind: ActivityKind::Message,
        at_ms: Some(entry.message.sent_at_ms),
        text: copy::agent_activity_message(
            &bus_sender(entry),
            &escape_control(&entry.message.body),
        ),
    });
    let older = worked.commits.len().saturating_sub(theme::AGENT_ACTIVITY_MAX_ENTRIES);
    let committed =
        worked.commits.iter().skip(older).flat_map(|commit| {
            let at_ms = Some(commit.committed_at_ms);
            let text = copy::agent_activity_commit(&commit.short_id, &commit.subject);
            let files = commit.files.iter().collect();
            std::iter::once(ActivityRow { kind: ActivityKind::Commit, at_ms, text })
                .chain(file_rows(files, commit.files.len() as u64, at_ms))
        });
    let mut rows: Vec<ActivityRow> = Vec::new();
    let prepared = prepared_row(detail);
    let untimed_at = working.or(prepared.as_ref().and_then(|row| row.at_ms));
    for row in prepared
        .into_iter()
        .chain(refused_row(detail))
        .chain(tool_rows(calls, working))
        .chain(said)
        .chain(failed)
        .chain(command_rows(worked.commands))
        .chain(committed)
        .chain(uncommitted_file_rows(worked))
    {
        if row.kind == ActivityKind::File
            || !rows.iter().any(|known| known.kind == row.kind && known.text == row.text)
        {
            rows.push(row);
        }
    }
    rows.sort_by_key(|row| row.at_ms.or(untimed_at));
    rows.extend(end_row(detail));
    rows
}
