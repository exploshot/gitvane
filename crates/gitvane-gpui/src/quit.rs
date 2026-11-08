use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AsyncApp, Entity, KeyBinding, Window, actions};
use shared_errors::{Error, Result};

use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, ToastAction};
use crate::remote::RemoteRuntime;
use crate::runtime::{DashboardRuntime, RuntimeFuture, run_on};
use crate::shortcuts::Platform;

actions!(gitvane, [QuitApplication]);

pub const QUIT_DRAIN_BUDGET: Duration = Duration::from_secs(5);
const MAC_QUIT_KEYSTROKE: &str = "cmd-q";
const OTHER_QUIT_KEYSTROKE: &str = "ctrl-q";

pub async fn bounded<T>(budget: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(budget, work)
        .await
        .map_err(|_| Error::Ipc { detail: copy::QUIT_DRAIN_TIMED_OUT.to_owned() })?
}

#[derive(Default)]
pub struct QuitGate {
    draining: Cell<bool>,
}

impl QuitGate {
    pub fn begin(&self) -> bool {
        !self.draining.replace(true)
    }

    pub fn end(&self) {
        self.draining.set(false);
    }
}

pub fn drain(
    remote: &RemoteRuntime,
    runtime: &DashboardRuntime,
    budget: Duration,
) -> RuntimeFuture<()> {
    let shutdown = remote.shutdown();
    let deactivated = runtime.deactivate();
    run_on(
        runtime.handle(),
        bounded(budget, async move {
            let remote = shutdown.await;
            let dashboard = deactivated.await.map_err(|error| Error::Ipc {
                detail: format!("{}: {error}", copy::QUIT_DEACTIVATE_FAILED),
            });
            remote.and(dashboard)
        }),
    )
}

fn quit_keystroke() -> &'static str {
    match Platform::current() {
        Platform::Mac => MAC_QUIT_KEYSTROKE,
        Platform::Other => OTHER_QUIT_KEYSTROKE,
    }
}

pub fn route_window_close_through_drain(window: &Window, cx: &App) {
    window.on_window_should_close(cx, |window, cx| {
        window.dispatch_action(Box::new(QuitApplication), cx);
        false
    });
}

pub fn install(
    remote: Arc<RemoteRuntime>,
    runtime: DashboardRuntime,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    cx: &mut App,
) -> Result<()> {
    let binding =
        KeyBinding::load(quit_keystroke(), Box::new(QuitApplication), None, false, None, cx)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
    cx.bind_keys([binding]);
    let gate = Rc::new(QuitGate::default());
    cx.on_action(move |_: &QuitApplication, cx: &mut App| {
        if !gate.begin() {
            return;
        }
        let work = drain(&remote, &runtime, QUIT_DRAIN_BUDGET);
        let (gate, jobs, messages) = (Rc::clone(&gate), jobs.clone(), messages.clone());
        cx.spawn(async move |cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_QUIT_DRAIN, work, cx).await;
            gate.end();
            match outcome {
                Ok(()) => cx.update(|cx| cx.quit()),
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push_with_action(
                        copy::QUIT_DRAIN_FAILED,
                        Some(error.to_string()),
                        ToastAction::new(copy::FORCE_QUIT, |_, cx| cx.quit()),
                        cx,
                    )
                }),
            }
        })
        .detach();
    });
    Ok(())
}
