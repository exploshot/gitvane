use std::cell::Cell;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AsyncApp, Entity, KeyBinding, Window, actions};
use shared_errors::{Error, Result};
use store::{CacheInstance, StoreHandle, compact_cache_store, seal_cache_store};
use tokio::runtime::Handle;
use workspace_runtime::blocking::run_blocking;

use crate::copy;
use crate::jobs::{BackgroundJobs, track, track_routine};
use crate::messages::{MessageCentre, MessageSeverity, ToastAction};
use crate::remote::RemoteRuntime;
use crate::runtime::{DashboardRuntime, RuntimeFuture, run_on};
use crate::shortcuts::Platform;

actions!(gitvane, [QuitApplication]);

pub const QUIT_DRAIN_BUDGET: Duration = Duration::from_secs(5);
pub const QUIT_DRAIN_OPERATION: &str = "quit_drain";
pub const RUNTIME_SHUTDOWN_BUDGET: Duration = Duration::from_secs(1);
const CACHE_SEAL_BUDGET: Duration = Duration::from_secs(1);
const CACHE_SEAL_OPERATION: &str = "cache_seal";
const CACHE_COMPACTION_DELAY: Duration = Duration::from_secs(30);
const CACHE_COMPACTION_OPERATION: &str = "cache_compaction";
const CACHE_NOT_SEALED: &str = "the cache was not sealed; the next start repairs it";
const MAC_QUIT_KEYSTROKE: &str = "cmd-q";
const OTHER_QUIT_KEYSTROKE: &str = "ctrl-q";

pub async fn bounded<T>(budget: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(budget, work)
        .await
        .map_err(|_| Error::OperationTimedOut { operation: QUIT_DRAIN_OPERATION, budget })?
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
            QuitStage::Idle => {
                self.stage.set(QuitStage::Draining);
                QuitStep::Drain
            }
            QuitStage::Draining | QuitStage::Drained => QuitStep::Wait,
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

#[derive(Clone)]
pub struct CacheSettler {
    data_dir: PathBuf,
    cache: Arc<StoreHandle>,
}

impl CacheSettler {
    pub fn new(data_dir: PathBuf, cache: Arc<StoreHandle>) -> Self {
        Self { data_dir, cache }
    }

    pub async fn seal(self) {
        let sealing = run_blocking(CACHE_SEAL_OPERATION, move || seal_cache_store(&self.cache));
        if let Err(error) = bounded(CACHE_SEAL_BUDGET, sealing).await {
            tracing::warn!(%error, "{CACHE_NOT_SEALED}");
        }
    }

    pub fn compact_after_start(
        self,
        handle: Handle,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        cx: &App,
    ) {
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(CACHE_COMPACTION_DELAY).await;
            let compacting = run_on(
                &handle,
                run_blocking(CACHE_COMPACTION_OPERATION, move || {
                    compact_cache_store(&self.data_dir, &CacheInstance::gui(), &self.cache)
                }),
            );
            let outcome =
                track_routine(&jobs, &messages, copy::JOB_COMPACTING_CACHE, compacting, cx).await;
            if let Err(error) = outcome {
                messages.update(cx, |messages, cx| {
                    messages.push_error(copy::CACHE_COMPACTION_FAILED, &error, cx)
                });
            }
        })
        .detach();
    }
}

pub fn drain(
    remote: &RemoteRuntime,
    runtime: &DashboardRuntime,
    cache: CacheSettler,
    budget: Duration,
) -> RuntimeFuture<()> {
    let shutdown = remote.shutdown();
    let deactivated = runtime.deactivate();
    run_on(runtime.handle(), async move {
        let drained = bounded(budget, async move {
            let remote = shutdown.await;
            let dashboard = deactivated.await.map_err(|error| Error::Ipc {
                detail: format!("{}: {error}", copy::QUIT_DEACTIVATE_FAILED),
            });
            remote.and(dashboard)
        })
        .await;
        cache.seal().await;
        drained
    })
}

pub fn quit_keystroke() -> &'static str {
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

pub fn binding(keystroke: &str, cx: &App) -> Result<KeyBinding> {
    KeyBinding::load(keystroke, Box::new(QuitApplication), None, false, None, cx)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn install<D, T>(
    keystroke: &str,
    drain: D,
    terminate: T,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    gate: Rc<QuitGate>,
    cx: &mut App,
) -> Result<()>
where
    D: Fn() -> RuntimeFuture<()> + 'static,
    T: Fn(&App) + Clone + 'static,
{
    cx.bind_keys([binding(keystroke, cx)?]);
    cx.on_action(move |_: &QuitApplication, cx: &mut App| {
        match gate.request() {
            QuitStep::Wait => return,
            QuitStep::Force => return terminate(cx),
            QuitStep::Drain => {}
        }
        let work = drain();
        let (gate, jobs, messages) = (Rc::clone(&gate), jobs.clone(), messages.clone());
        let terminate = terminate.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_QUIT_DRAIN, work, cx).await;
            gate.settle(outcome.is_ok());
            match outcome {
                Ok(()) => cx.update(|cx| terminate(cx)),
                Err(error) => {
                    let force = ToastAction::new(copy::FORCE_QUIT, move |_, cx| terminate(cx));
                    messages.update(cx, |messages, cx| {
                        messages.push_severity(
                            MessageSeverity::Error,
                            copy::QUIT_DRAIN_FAILED,
                            Some(error.to_string()),
                            Some(force),
                            cx,
                        )
                    })
                }
            }
        })
        .detach();
    });
    Ok(())
}
