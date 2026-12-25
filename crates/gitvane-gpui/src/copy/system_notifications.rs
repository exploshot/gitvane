use gitvane_core::notifications::{NotificationEvent, NotificationKind};
use shared_errors::NotificationRejection;

pub const NOTIFICATION_DELIVERY_GROUP: &str = "Delivery";
pub const NOTIFICATION_DELIVERY_ID: &str = "notification-delivery";
pub const NOTIFICATION_DELIVERY_TITLE: &str = "System notifications";
pub const NOTIFICATION_DELIVERY_OFF: &str = "Off. Turn on a kind above to be notified.";
pub const NOTIFICATION_DELIVERY_CHECKING: &str = "Asking the system.";
pub const NOTIFICATION_DELIVERY_READY: &str = "The system accepts notifications from GitVane.";
pub const NOTIFICATION_NO_SERVICE: &str =
    "This system has no notification service for GitVane. The message list stays complete.";
pub const NOTIFICATION_REFUSED: &str =
    "The system does not allow notifications from GitVane. Change this in the system settings.";
pub const NOTIFICATION_UNKNOWN_PLACE: &str = "This notification points to no known place.";
pub const NOTIFICATION_LOCK_UNAVAILABLE: &str =
    "Notifications could not check whether another GitVane window already shows them.";
pub const NOTIFICATION_OPEN_FAILED: &str = "The notification could not be opened";
pub const NOTIFICATION_SOURCE_FAILED: &str = "Notifications could not be prepared";
pub const JOB_OPENING_NOTIFIED_REVIEW: &str = "Opening pull request";

const LINE_SEPARATOR: &str = "\n";
const PART_SEPARATOR: &str = ": ";
const TITLE_SEPARATOR: &str = " - ";
const NIGHT_BUILD_SUBJECT: &str = "Night build";
const AGENT_SUBJECT: &str = "Agent run";

pub const fn notification_rejection(reason: NotificationRejection) -> &'static str {
    match reason {
        NotificationRejection::NoService => NOTIFICATION_NO_SERVICE,
        NotificationRejection::PermissionRefused => NOTIFICATION_REFUSED,
        NotificationRejection::TargetUnknown => NOTIFICATION_UNKNOWN_PLACE,
        NotificationRejection::LockUnavailable => NOTIFICATION_LOCK_UNAVAILABLE,
    }
}

fn state_text(kind: NotificationKind) -> String {
    match kind {
        NotificationKind::ChecksPassed => "checks passed".to_owned(),
        NotificationKind::ChecksFailed => "checks failed".to_owned(),
        NotificationKind::AgentWaiting { .. } => "an agent waits for your answer".to_owned(),
        NotificationKind::AgentFinished => "an agent run finished".to_owned(),
        NotificationKind::AgentFailed => "an agent run failed".to_owned(),
        NotificationKind::NightBuild { started, failed } => {
            format!("{started} builds started, {failed} need attention")
        }
        NotificationKind::ReviewRequested => "your review is requested".to_owned(),
        NotificationKind::Approved => "approved".to_owned(),
        NotificationKind::ChangesRequested => "changes requested".to_owned(),
    }
}

pub fn notification_line(event: &NotificationEvent, titles: bool) -> String {
    let mut line = match (&event.repository, event.number) {
        (Some(repository), Some(number)) => format!("{repository} #{number}"),
        (Some(repository), None) => repository.clone(),
        (None, _) if matches!(event.kind, NotificationKind::NightBuild { .. }) => {
            NIGHT_BUILD_SUBJECT.to_owned()
        }
        (None, _) => AGENT_SUBJECT.to_owned(),
    };
    line.push_str(PART_SEPARATOR);
    line.push_str(&state_text(event.kind));
    if let Some(title) = event.title.as_ref().filter(|_| titles) {
        line.push_str(TITLE_SEPARATOR);
        line.push_str(title);
    }
    line
}

pub fn notification_group_title(count: usize) -> String {
    format!("{count} updates")
}

pub fn notification_group_body(events: &[NotificationEvent], titles: bool, shown: usize) -> String {
    let mut lines: Vec<_> =
        events.iter().take(shown).map(|event| notification_line(event, titles)).collect();
    if events.len() > shown {
        lines.push(format!("and {} more", events.len() - shown));
    }
    lines.join(LINE_SEPARATOR)
}
