use block2::RcBlock;
use gpui::{App, AsyncApp, Task};
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError};
use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};
use shared_errors::NotificationRejection;

use super::Availability;

pub(super) fn check(cx: &App) -> Task<Availability> {
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return Task::ready(Err(NotificationRejection::NoService));
    }
    let (sender, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let completion = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        if sender.send(granted.as_bool()).is_err() {
            tracing::warn!("the notification permission answer arrived too late");
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &completion,
        );
    cx.spawn(async move |_: &mut AsyncApp| match answers.recv().await {
        Some(true) => Ok(()),
        Some(false) => Err(NotificationRejection::PermissionRefused),
        None => Err(NotificationRejection::NoService),
    })
}
