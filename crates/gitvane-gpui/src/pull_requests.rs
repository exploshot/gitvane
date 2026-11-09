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
use tokio::sync::Mutex;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::runtime::{RuntimeFuture, run_on};

const POLL_RETRY_SECONDS: u64 = 60;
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

    pub fn changes(&self) -> PrInboxChangeReceiver {
        self.changes.clone()
    }

    pub fn start_polling(&self, failures: UnboundedSender<Error>) {
        let environment = Arc::clone(&self.environment);
        let sink = Arc::clone(&self.sink);
        let emitter = Arc::clone(&self.emitter);
        self.handle.spawn(async move {
            let mut reported = false;
            loop {
                let delay =
                    match poll_dashboard_pull_requests(&environment, &sink, Arc::clone(&emitter))
                        .await
                    {
                        Ok(outcome) => {
                            reported = false;
                            u64::from(outcome.next_poll_after_seconds)
                        }
                        Err(error) => {
                            if !reported && failures.send(error).is_err() {
                                break;
                            }
                            reported = true;
                            POLL_RETRY_SECONDS
                        }
                    };
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
        });
    }
}
