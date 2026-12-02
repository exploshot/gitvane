use chrono::{DateTime, Utc};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderCheck, ProviderPullRequestEvent, ProviderPullRequestEventKind,
};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;
use crate::model::TimelineRow;
use crate::model::provider_card::{CHECK_FAILURE_STATES, check_state};
use crate::model::times::{local_label, relative_short};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEntry {
    label: String,
    tone: BadgeTone,
    epoch: i64,
    absolute: String,
}

fn parse_time(value: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|at| at.with_timezone(&Utc))
        .map_err(|_| Error::Validation { reason: copy::REVIEW_EVENT_TIME_INVALID.to_owned() })
}

fn entry(label: String, tone: BadgeTone, at: DateTime<Utc>) -> TimelineEntry {
    TimelineEntry { label, tone, epoch: at.timestamp(), absolute: local_label(at) }
}

fn event_style(kind: ProviderPullRequestEventKind) -> (BadgeTone, &'static str) {
    match kind {
        ProviderPullRequestEventKind::Opened => (BadgeTone::Accent, copy::REVIEW_EVENT_OPENED),
        ProviderPullRequestEventKind::CommitsPushed => {
            (BadgeTone::Neutral, copy::REVIEW_EVENT_COMMITS_PUSHED)
        }
        ProviderPullRequestEventKind::ReviewRequested => {
            (BadgeTone::Neutral, copy::REVIEW_EVENT_REVIEW_REQUESTED)
        }
        ProviderPullRequestEventKind::Reviewed => (BadgeTone::Info, copy::REVIEW_EVENT_REVIEWED),
        ProviderPullRequestEventKind::Labeled => (BadgeTone::Neutral, copy::REVIEW_EVENT_LABELED),
    }
}

pub fn timeline_entries(events: &[ProviderPullRequestEvent]) -> Result<Vec<TimelineEntry>> {
    events
        .iter()
        .map(|event| {
            let (tone, summary) = event_style(event.kind);
            let actor = escape_control(&event.actor.login);
            Ok(entry(copy::review_event_line(&actor, summary), tone, parse_time(&event.at)?))
        })
        .collect()
}

pub fn ci_finished_entry<'a>(
    checks: impl Iterator<Item = &'a ProviderCheck>,
    head_oid: &str,
) -> Result<Option<TimelineEntry>> {
    let mut latest: Option<DateTime<Utc>> = None;
    let mut failed = false;
    for check in checks.filter(|check| check.head_oid.is_empty() || check.head_oid == head_oid) {
        let Some(completed) = check.completed_at.as_deref() else {
            return Ok(None);
        };
        latest = latest.max(Some(parse_time(completed)?));
        failed |= CHECK_FAILURE_STATES.contains(&check_state(check));
    }
    let tone = if failed { BadgeTone::Danger } else { BadgeTone::Success };
    Ok(latest.map(|at| entry(copy::REVIEW_EVENT_CI_FINISHED.to_owned(), tone, at)))
}

pub fn timeline_rows<'a>(
    entries: impl Iterator<Item = &'a TimelineEntry>,
    now: i64,
) -> Vec<TimelineRow> {
    let mut ordered: Vec<&TimelineEntry> = entries.collect();
    ordered.sort_by_key(|entry| entry.epoch);
    ordered
        .into_iter()
        .map(|entry| TimelineRow {
            label: entry.label.clone(),
            state: None,
            tone: entry.tone,
            timing: Some(relative_short(entry.epoch, now)),
            absolute: Some(entry.absolute.clone()),
        })
        .collect()
}
