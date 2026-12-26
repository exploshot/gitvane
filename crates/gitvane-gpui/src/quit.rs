use std::cell::Cell;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AsyncApp, Entity, KeyBinding, KeyBindingContextPredicate, Window, actions};
use shared_errors::{Error, Result};
use store::{CacheCompaction, CacheInstance, StoreHandle, compact_cache_store, seal_cache_store};
use tokio::runtime::Handle;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::jobs::GitScheduler;

use crate::copy;
use crate::jobs::{BackgroundJobs, JobOutcome, track, track_routine};
use crate::messages::{MessageCentre, MessageSeverity, ToastAction};
use crate::model::QuitAgreement;
use crate::remote::RemoteRuntime;
use crate::runtime::{DashboardRuntime, RepositoryRuntime, RuntimeFuture, run_on};
use crate::shortcuts::Platform;
use crate::views::{pending_install_work, withdraw_install};

actions!(gitvane, [QuitApplication]);

pub const QUIT_DRAIN_BUDGET: Duration = Duration::from_secs(5);
pub const QUIT_DRAIN_OPERATION: &str = "quit_drain";
pub const RUNTIME_SHUTDOWN_BUDGET: Duration = Duration::from_secs(1);
pub const PREVIEW_STOP_BUDGET: Duration = Duration::from_secs(8);
const PREVIEWS_NOT_STOPPED: &str =
    "a running preview or test command was not stopped before the quit";
pub const EXIT_BUDGET: Duration = Duration::from_secs(3);
pub const LAST_RESORT_EXIT_BUDGET: Duration = Duration::from_secs(60);
const EXIT_QUIT: i32 = 0;
const CACHE_SEAL_BUDGET: Duration = Duration::from_secs(1);
const CACHE_SEAL_OPERATION: &str = "cache_seal";
const CACHE_IDLE_SPAN: Duration = Duration::from_secs(30);
const CACHE_COMPACTION_OPERATION: &str = "cache_compaction";
const CACHE_NOT_SEALED: &str = "the cache was not sealed; the next start repairs it";
const MAC_QUIT_KEYSTROKE: &str = "cmd-q";
const OTHER_QUIT_KEYSTROKE: &str = "ctrl-q";
const OUTSIDE_TERMINAL_CONTEXT: &str = "!Terminal";

pub async fn bounded<T>(budget: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(budget, work)
        .await
        .map_err(|_| Error::OperationTimedOut { operation: QUIT_DRAIN_OPERATION, budget })?
}

pub async fn close_terminal_sessions(sessions: Vec<gitvane_terminal::Session>) {
    let closing: Vec<_> = sessions.iter().map(gitvane_terminal::Session::close).collect();
    for session in &closing {
        session.wait().await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitStage {
    Idle,
    Draining,
    Forced,
    Drained,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitStep {
    Drain,
    Wait,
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
    pub fn idle(&self) -> bool {
        self.stage.get() == QuitStage::Idle
    }

    pub fn request(&self) -> QuitStep {
        match self.stage.get() {
            QuitStage::Idle => {
                self.stage.set(QuitStage::Draining);
                QuitStep::Drain
            }
            QuitStage::Draining | QuitStage::Forced | QuitStage::Drained => QuitStep::Wait,
        }
    }

    pub fn settle(&self, drained: bool) {
        self.stage.set(if drained { QuitStage::Drained } else { QuitStage::Idle });
    }

    pub fn force(&self) {
        self.stage.set(QuitStage::Forced);
    }

    pub fn settled(&self) -> bool {
        matches!(self.stage.get(), QuitStage::Forced | QuitStage::Drained)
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

    pub fn compact_when_idle(
        self,
        handle: Handle,
        scheduler: GitScheduler,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        cx: &App,
    ) {
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut seen = self.cache.writes_begun();
            loop {
                cx.background_executor().timer(CACHE_IDLE_SPAN).await;
                let previous = std::mem::replace(&mut seen, self.cache.writes_begun());
                if previous != seen || scheduler.admitted_count() > 0 {
                    continue;
                }
                let Self { data_dir, cache } = self.clone();
                let compacting = run_on(
                    &handle,
                    run_blocking(CACHE_COMPACTION_OPERATION, move || {
                        compact_cache_store(&data_dir, &CacheInstance::gui(), &cache)
                    }),
                );
                let label = copy::JOB_COMPACTING_CACHE;
                match track_routine(
                    &jobs,
                    &messages,
                    label,
                    compacting,
                    |_| JobOutcome::Finished,
                    cx,
                )
                .await
                {
                    Ok(CacheCompaction::Interrupted) => {}
                    Ok(CacheCompaction::NotDue | CacheCompaction::Compacted) => return,
                    Err(error) => {
                        return messages.update(cx, |messages, cx| {
                            messages.push_error(copy::CACHE_COMPACTION_FAILED, &error, cx)
                        });
                    }
                }
            }
        })
        .detach();
    }
}

pub fn exit_if_still_running_after(budget: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(budget);
        std::process::exit(EXIT_QUIT)
    });
}

const TERMINALS_NOT_CLOSED: &str =
    "a terminal session was not closed before the quit; the drain continues without it";
const TERMINAL_DRAIN_REAP_MARGIN: Duration = Duration::from_secs(1);

pub fn drain(
    remote: &Arc<RemoteRuntime>,
    runtime: &DashboardRuntime,
    scheduler: GitScheduler,
    cache: CacheSettler,
    budget: Duration,
    terminal_sessions: Vec<gitvane_terminal::Session>,
) -> RuntimeFuture<()> {
    let (remote, dashboard) = (Arc::clone(remote), runtime.clone());
    run_on(runtime.handle(), async move {
        let terminal_drain_budget =
            gitvane_terminal::TERMINAL_CLOSE_GRACE + TERMINAL_DRAIN_REAP_MARGIN;
        let terminals = bounded(terminal_drain_budget, async move {
            close_terminal_sessions(terminal_sessions).await;
            Ok(())
        });
        let mutations = bounded(budget, async move {
            scheduler.mutations_finished().await;
            remote.shutdown().await?;
            dashboard.deactivate().await.map_err(|error| Error::Ipc {
                detail: format!("{}: {error}", copy::QUIT_DEACTIVATE_FAILED),
            })?;
            scheduler.shutdown_and_drain().await
        });
        let (terminals, drained) = tokio::join!(terminals, mutations);
        if let Err(error) = terminals {
            tracing::warn!(%error, "{TERMINALS_NOT_CLOSED}");
        }
        cache.seal().await;
        drained
    })
}

pub fn stop_repository_runs(runtime: &RepositoryRuntime) -> RuntimeFuture<()> {
    let host = runtime.preview_host();
    let bisect_runs = runtime.end_bisect_runs();
    run_on(&runtime.handle, async move {
        let stopping = async { tokio::join!(bisect_runs, async { host?.stop_all().await }).1 };
        if let Err(error) = bounded(PREVIEW_STOP_BUDGET, stopping).await {
            tracing::warn!(%error, "{PREVIEWS_NOT_STOPPED}");
        }
        Ok(())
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

fn quit_context() -> Result<Option<Rc<KeyBindingContextPredicate>>> {
    match Platform::current() {
        Platform::Mac => Ok(None),
        Platform::Other => KeyBindingContextPredicate::parse(OUTSIDE_TERMINAL_CONTEXT)
            .map(|predicate| Some(Rc::new(predicate)))
            .map_err(|error| Error::Validation { reason: error.to_string() }),
    }
}

pub fn binding(keystroke: &str, cx: &App) -> Result<KeyBinding> {
    KeyBinding::load(keystroke, Box::new(QuitApplication), quit_context()?, false, None, cx)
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
        if gate.request() == QuitStep::Wait {
            return;
        }
        let work = drain();
        let (gate, jobs, messages) = (Rc::clone(&gate), jobs.clone(), messages.clone());
        let terminate = terminate.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_QUIT_DRAIN, work, cx).await;
            gate.settle(outcome.is_ok());
            match outcome {
                Ok(()) => {
                    if let Some(install) = cx.update(pending_install_work) {
                        let label = copy::JOB_INSTALLING_UPDATE;
                        if let Err(error) = track(&jobs, &messages, label, install, cx).await {
                            tracing::error!(%error, "GitVane could not be started again");
                        }
                    }
                    cx.update(|cx| {
                        cx.default_global::<QuitAgreement>().end();
                        terminate(cx)
                    })
                }
                Err(error) => {
                    cx.update(|cx| {
                        cx.default_global::<QuitAgreement>().withdraw();
                        withdraw_install(cx);
                    });
                    let force = ToastAction::new(copy::FORCE_QUIT, move |_, cx| {
                        gate.force();
                        cx.default_global::<QuitAgreement>().end();
                        terminate(cx)
                    });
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
