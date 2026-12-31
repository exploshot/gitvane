use crate::symbols::{PART_SEPARATOR, TITLE_SEPARATOR};
use gitvane_core::notifications::{NotificationEvent, NotificationKind};
use shared_errors::NotificationRejection;

const LINE_SEPARATOR: &str = "\n";

pub fn notification_rejection(reason: NotificationRejection) -> &'static str {
    match reason {
        NotificationRejection::NoService => super::NOTIFICATION_REJECTED_NO_SERVICE.as_str(),
        NotificationRejection::PermissionRefused => {
            super::NOTIFICATION_REJECTED_NOT_ALLOWED.as_str()
        }
        NotificationRejection::TargetUnknown => {
            super::NOTIFICATION_REJECTED_UNKNOWN_TARGET.as_str()
        }
        NotificationRejection::LockUnavailable => {
            super::NOTIFICATION_REJECTED_CHECK_FAILED.as_str()
        }
    }
}

fn state_text(kind: NotificationKind) -> String {
    match kind {
        NotificationKind::ChecksPassed => super::NOTIFICATION_STATE_CHECKS_PASSED.to_owned(),
        NotificationKind::ChecksFailed => super::NOTIFICATION_STATE_CHECKS_FAILED.to_owned(),
        NotificationKind::AgentWaiting { .. } => super::NOTIFICATION_STATE_AGENT_WAITING.to_owned(),
        NotificationKind::AgentFinished => super::NOTIFICATION_STATE_AGENT_FINISHED.to_owned(),
        NotificationKind::AgentFailed => super::NOTIFICATION_STATE_AGENT_FAILED.to_owned(),
        NotificationKind::NightBuild { started, failed } => {
            super::notification_state_night_build(started, failed)
        }
        NotificationKind::ReviewRequested => super::NOTIFICATION_STATE_REVIEW_REQUESTED.to_owned(),
        NotificationKind::Approved => super::NOTIFICATION_STATE_APPROVED.to_owned(),
        NotificationKind::ChangesRequested => {
            super::NOTIFICATION_STATE_CHANGES_REQUESTED.to_owned()
        }
    }
}

pub fn notification_line(event: &NotificationEvent, titles: bool) -> String {
    let mut line = match (&event.repository, event.number) {
        (Some(repository), Some(number)) => format!("{repository} #{number}"),
        (Some(repository), None) => repository.clone(),
        (None, _) if matches!(event.kind, NotificationKind::NightBuild { .. }) => {
            super::NIGHT_BUILD_SUBJECT.to_owned()
        }
        (None, _) => super::AGENT_SUBJECT.to_owned(),
    };
    line.push_str(PART_SEPARATOR);
    line.push_str(&state_text(event.kind));
    if let Some(title) = event.title.as_ref().filter(|_| titles) {
        line.push_str(TITLE_SEPARATOR);
        line.push_str(title);
    }
    line
}

pub fn notification_group_body(events: &[NotificationEvent], titles: bool, shown: usize) -> String {
    let mut lines: Vec<_> =
        events.iter().take(shown).map(|event| notification_line(event, titles)).collect();
    if events.len() > shown {
        lines.push(super::notification_and_more(events.len() - shown));
    }
    lines.join(LINE_SEPARATOR)
}
