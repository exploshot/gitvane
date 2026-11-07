use std::sync::Arc;
use std::time::Duration;

use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequests, load_dashboard_pull_requests, poll_dashboard_pull_requests,
    restore_dashboard_accounts, sweep_dashboard_pull_requests,
};
use gitvane_core::pr_fact_refresh::FactRefreshEmitter;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::pull_request_inbox_watch::{PrInboxChangeReceiver, PrInboxWatchSink};
use shared_errors::{Error, Result};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;
use workspace_runtime::unix_millis;

use crate::runtime::{RuntimeFuture, run_on};

const POLL_RETRY_SECONDS: u64 = 60;
const MILLIS_PER_SECOND: i64 = 1_000;

pub fn now_seconds() -> Result<i64> {
    unix_millis::now()
        .map(|millis| millis / MILLIS_PER_SECOND)
        .map_err(|error| Error::Validation { reason: format!("{error:?}") })
}

fn ignore_fact_refreshes() -> FactRefreshEmitter {
    Arc::new(|_| Ok(()))
}

pub struct PullRequestRuntime {
    handle: Handle,
    environment: Arc<ProviderEnvironment>,
    sink: Arc<PrInboxWatchSink>,
    changes: PrInboxChangeReceiver,
}

impl PullRequestRuntime {
    pub fn new(handle: Handle, environment: Arc<ProviderEnvironment>) -> Self {
        let (sink, changes) = PrInboxWatchSink::channel();
        Self { handle, environment, sink: Arc::new(sink), changes }
    }

    pub fn restore(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            restore_dashboard_accounts(&environment, ignore_fact_refreshes()).await.map(|_| ())
        })
    }

    pub fn load(&self) -> RuntimeFuture<DashboardPullRequests> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move { load_dashboard_pull_requests(&environment).await })
    }

    pub fn sweep(&self) -> RuntimeFuture<()> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            sweep_dashboard_pull_requests(&environment, ignore_fact_refreshes()).await.map(|_| ())
        })
    }

    pub fn changes(&self) -> PrInboxChangeReceiver {
        self.changes.clone()
    }

    pub fn start_polling(&self, failures: UnboundedSender<Error>) {
        let environment = Arc::clone(&self.environment);
        let sink = Arc::clone(&self.sink);
        self.handle.spawn(async move {
            let mut reported = false;
            loop {
                let delay = match poll_dashboard_pull_requests(
                    &environment,
                    &sink,
                    ignore_fact_refreshes(),
                )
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
