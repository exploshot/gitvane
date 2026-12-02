use chrono::{DateTime, Utc};
use providers::avatar::AvatarOrigin;
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderActorKind, ProviderPullRequestEvent, ProviderPullRequestEventKind,
};

use crate::atoms::{AvatarSource, IconName};
use crate::copy;
use crate::messages::escape_control;
use crate::model::detail::initials;
use crate::model::person_picture::login_picture;
use crate::model::times::{local_label, relative_short};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEntry {
    kind: ProviderPullRequestEventKind,
    actor: String,
    picture: Option<AvatarSource>,
    epoch: i64,
    absolute: String,
}

#[derive(Debug, Clone)]
pub struct ReviewTimelineRow {
    pub icon: IconName,
    pub actor: String,
    pub initials: String,
    pub picture: Option<AvatarSource>,
    pub summary: &'static str,
    pub relative: String,
    pub absolute: String,
}

pub fn timeline_entries(
    events: &[ProviderPullRequestEvent],
    origin: &AvatarOrigin,
) -> Result<Vec<TimelineEntry>> {
    events
        .iter()
        .map(|event| {
            let at = DateTime::parse_from_rfc3339(&event.at)
                .map_err(|_| Error::Validation {
                    reason: copy::REVIEW_EVENT_TIME_INVALID.to_owned(),
                })?
                .with_timezone(&Utc);
            Ok(TimelineEntry {
                kind: event.kind,
                actor: escape_control(&event.actor.login),
                picture: matches!(event.actor.kind, None | Some(ProviderActorKind::User))
                    .then(|| login_picture(origin, &event.actor.login))
                    .flatten(),
                epoch: at.timestamp(),
                absolute: local_label(at),
            })
        })
        .collect()
}

pub fn timeline_rows(entries: &[TimelineEntry], now: i64) -> Vec<ReviewTimelineRow> {
    entries
        .iter()
        .map(|entry| {
            let (icon, summary) = match entry.kind {
                ProviderPullRequestEventKind::Opened => {
                    (IconName::GitPullRequest, copy::REVIEW_EVENT_OPENED)
                }
                ProviderPullRequestEventKind::CommitsPushed => {
                    (IconName::GitBranch, copy::REVIEW_EVENT_COMMITS_PUSHED)
                }
                ProviderPullRequestEventKind::ReviewRequested => {
                    (IconName::Eye, copy::REVIEW_EVENT_REVIEW_REQUESTED)
                }
                ProviderPullRequestEventKind::Reviewed => {
                    (IconName::MessageSquare, copy::REVIEW_EVENT_REVIEWED)
                }
                ProviderPullRequestEventKind::Labeled => {
                    (IconName::Tag, copy::REVIEW_EVENT_LABELED)
                }
            };
            ReviewTimelineRow {
                icon,
                initials: initials(&entry.actor),
                actor: entry.actor.clone(),
                picture: entry.picture.clone(),
                summary,
                relative: relative_short(entry.epoch, now),
                absolute: entry.absolute.clone(),
            }
        })
        .collect()
}
