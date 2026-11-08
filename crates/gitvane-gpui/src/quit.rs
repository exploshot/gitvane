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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitStage {
    Idle,
    Draining,
    Failed,
    Drained,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitStep {
    Drain,
    Wait,
    Force,
}

pub struct QuitGate {
    stage: Cell<QuitStage>,
}

impl Default for QuitGate {
    fn default() -> Self {
        Self { stage: Cell::new(QuitStage::Idle) }
    }
}

impl QuitGate {
    pub fn request(&self) -> QuitStep {
        match self.stage.get() {
            QuitStage::Idle | QuitStage::Drained => {
                self.stage.set(QuitStage::Draining);
                QuitStep::Drain
            }
            QuitStage::Draining => QuitStep::Wait,
            QuitStage::Failed => QuitStep::Force,
        }
    }

    pub fn settle(&self, drained: bool) {
        self.stage.set(if drained { QuitStage::Drained } else { QuitStage::Failed });
    }

    pub fn drained(&self) -> bool {
        self.stage.get() == QuitStage::Drained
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
    gate: Rc<QuitGate>,
    cx: &mut App,
) -> Result<()> {
    let binding =
        KeyBinding::load(quit_keystroke(), Box::new(QuitApplication), None, false, None, cx)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
    cx.bind_keys([binding]);
    cx.on_action(move |_: &QuitApplication, cx: &mut App| {
        match gate.request() {
            QuitStep::Wait => return,
            QuitStep::Force => return cx.quit(),
            QuitStep::Drain => {}
        }
        let work = drain(&remote, &runtime, QUIT_DRAIN_BUDGET);
        let (gate, jobs, messages) = (Rc::clone(&gate), jobs.clone(), messages.clone());
        cx.spawn(async move |cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_QUIT_DRAIN, work, cx).await;
            gate.settle(outcome.is_ok());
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
