use std::time::Duration;

use dbus::blocking::Connection;
use gpui::{App, AppContext, Task};
use shared_errors::NotificationRejection;

use super::Availability;

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
const INFORMATION_METHOD: &str = "GetServerInformation";
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

fn probe() -> Availability {
    let missing = |error: dbus::Error| {
        tracing::info!(%error, "no notification service answered");
        NotificationRejection::NoService
    };
    let connection = Connection::new_session().map_err(missing)?;
    let service = connection.with_proxy(SERVICE, OBJECT_PATH, ANSWER_TIMEOUT);
    let _: (String, String, String, String) =
        service.method_call(SERVICE, INFORMATION_METHOD, ()).map_err(missing)?;
    Ok(())
}

pub(super) fn check(cx: &App) -> Task<Availability> {
    cx.background_spawn(async { probe() })
}
