use gpui::{App, Task};
use shared_errors::NotificationRejection;

use super::Availability;

pub(super) fn check(_: &App) -> Task<Availability> {
    Task::ready(Err(NotificationRejection::NoService))
}
