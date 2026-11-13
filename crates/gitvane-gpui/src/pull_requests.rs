use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequests, load_dashboard_pull_requests, poll_dashboard_pull_requests,
    restore_dashboard_accounts, sweep_dashboard_pull_requests,
};
use gitvane_core::pr_fact_refresh::{FactRefreshEmitter, PrFactRefreshEvent};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::pull_request_inbox_watch::{PrInboxChangeReceiver, PrInboxWatchSink};
use providers::contract::time::{Clock, SystemClock};
use shared_errors::{Error, Result};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, Notify};

use crate::runtime::{RuntimeFuture, run_on};

const POLL_RETRY_INITIAL_SECONDS: u64 = 5;
const POLL_RETRY_MAX_SECONDS: u64 = 60;
const POLL_RETRY_FACTOR: u32 = 2;
const REFRESH_CHANNEL_CLOSED: &str = "pull request refresh channel closed";

pub fn now_seconds() -> Result<i64> {
    SystemClock.unix_seconds()
}

fn forward_fact_refreshes(events: UnboundedSender<PrFactRefreshEvent>) -> FactRefreshEmitter {
    Arc::new(move |event| {
        events.send(event).map_err(|_| Error::Ipc { detail: REFRESH_CHANNEL_CLOSED.to_owned() })
    })
}

pub struct PullRequestRuntime {
    handle: Handle,
    environment: Arc<ProviderEnvironment>,
    sink: Arc<PrInboxWatchSink>,
    changes: PrInboxChangeReceiver,
    refreshes: Arc<Mutex<UnboundedReceiver<PrFactRefreshEvent>>>,
    emitter: FactRefreshEmitter,
    poll_wake: Arc<Notify>,
}

impl PullRequestRuntime {
    pub fn new(handle: Handle, environment: Arc<ProviderEnvironment>) -> Self {
        let (sink, changes) = PrInboxWatchSink::channel();
        let (events, refreshes) = unbounded_channel();
        Self {
            handle,
            environment,
            sink: Arc::new(sink),
            changes,
            refreshes: Arc::new(Mutex::new(refreshes)),
            emitter: forward_fact_refreshes(events),
            poll_wake: Arc::new(Notify::new()),
        }
    }

    pub fn emitter(&self) -> FactRefreshEmitter {
        Arc::clone(&self.emitter)
    }

    pub fn refreshes(&self) -> Arc<Mutex<UnboundedReceiver<PrFactRefreshEvent>>> {
        Arc::clone(&self.refreshes)
    }

    pub fn restore(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        let emitter = Arc::clone(&self.emitter);
        run_on(&self.handle, async move {
            restore_dashboard_accounts(&environment, emitter).await.map(|_| ())
        })
    }

    pub fn load(&self) -> RuntimeFuture<DashboardPullRequests> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_dashboard_pull_requests(&environment).await })
    }

    pub fn sweep(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        let emitter = Arc::clone(&self.emitter);
        run_on(&self.handle, async move {
            sweep_dashboard_pull_requests(&environment, emitter).await.map(|_| ())
        })
    }

    pub fn wake_poller(&self) {
        self.poll_wake.notify_one();
    }

    pub fn changes(&self) -> PrInboxChangeReceiver {
        self.changes.clone()
    }

    pub fn start_polling(&self, health: UnboundedSender<PollHealth>) {
        let environment = Arc::clone(&self.environment);
        let sink = Arc::clone(&self.sink);
        let emitter = Arc::clone(&self.emitter);
        let wake = Arc::clone(&self.poll_wake);
        self.handle.spawn(poll_with_backoff(PollBackoff::DEFAULT, health, wake, move || {
            let environment = Arc::clone(&environment);
            let sink = Arc::clone(&sink);
            let emitter = Arc::clone(&emitter);
            async move {
                poll_dashboard_pull_requests(&environment, &sink, emitter)
                    .await
                    .map(|outcome| Duration::from_secs(u64::from(outcome.next_poll_after_seconds)))
            }
        }));
    }
}

pub enum PollHealth {
    Failed(Error),
    Recovered,
}

#[derive(Debug, Clone, Copy)]
pub struct PollBackoff {
    pub initial: Duration,
    pub max: Duration,
}

impl PollBackoff {
    pub const DEFAULT: Self = Self {
        initial: Duration::from_secs(POLL_RETRY_INITIAL_SECONDS),
        max: Duration::from_secs(POLL_RETRY_MAX_SECONDS),
    };

    pub fn next(&self, current: Duration) -> Duration {
        current.saturating_mul(POLL_RETRY_FACTOR).min(self.max)
    }
}

pub async fn poll_with_backoff<Poll, Polling>(
    backoff: PollBackoff,
    health: UnboundedSender<PollHealth>,
    wake: Arc<Notify>,
    mut poll: Poll,
) where
    Poll: FnMut() -> Polling,
    Polling: Future<Output = Result<Duration>>,
{
    let mut failing = false;
    let mut retry = backoff.initial;
    loop {
        let delay = match poll().await {
            Ok(next) => {
                if failing {
                    failing = false;
                    if health.send(PollHealth::Recovered).is_err() {
                        return;
                    }
                }
                retry = backoff.initial;
                next
            }
            Err(error) => {
                if !failing {
                    failing = true;
                    if health.send(PollHealth::Failed(error)).is_err() {
                        return;
                    }
                }
                let wait = retry;
                retry = backoff.next(retry);
                wait
            }
        };
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = wake.notified() => retry = backoff.initial,
        }
    }
}
