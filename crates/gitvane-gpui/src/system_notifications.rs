use gitvane_core::notifications::{NotificationEvent, group_target};
use gpui::{App, SystemNotification, Task};
use shared_errors::{NotificationRejection, Result};

use crate::copy;
use crate::theme;

#[cfg(target_os = "macos")]
#[path = "system_notifications/macos.rs"]
mod platform;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[path = "system_notifications/linux.rs"]
mod platform;

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd")))]
#[path = "system_notifications/unsupported.rs"]
mod platform;

pub type Availability = std::result::Result<(), NotificationRejection>;

pub fn check(cx: &App) -> Task<Availability> {
    platform::check(cx)
}

pub fn compose(
    events: &[NotificationEvent],
    titles: bool,
    sequence: i64,
) -> Result<SystemNotification> {
    let (title, body) = match events {
        [event] => (copy::WINDOW_TITLE.to_owned(), copy::notification_line(event, titles)),
        _ => (
            copy::notification_group_title(events.len()),
            copy::notification_group_body(events, titles, theme::NOTIFICATION_SHOWN_LINES),
        ),
    };
    Ok(SystemNotification {
        tag: group_target(events).tag(sequence)?.into(),
        title: title.into(),
        body: body.into(),
        actions: Vec::new(),
    })
}
