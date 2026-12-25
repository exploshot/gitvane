use std::time::Duration;

use shared_errors::{Error, Result};
use tokio::signal::unix::{Signal, SignalKind, signal};

pub const LOCK_RELEASE_BUDGET: Duration = Duration::from_secs(2);
const EXIT_INTERRUPTED: i32 = 130;
const EXIT_TERMINATED: i32 = 143;

pub struct Signals {
    interrupt: Signal,
    terminate: Signal,
}

impl Signals {
    pub fn listen() -> Result<Self> {
        let on = |kind| signal(kind).map_err(|error| Error::Ipc { detail: error.to_string() });
        Ok(Self {
            interrupt: on(SignalKind::interrupt())?,
            terminate: on(SignalKind::terminate())?,
        })
    }

    pub async fn received(&mut self) -> i32 {
        tokio::select! {
            _ = self.interrupt.recv() => EXIT_INTERRUPTED,
            _ = self.terminate.recv() => EXIT_TERMINATED,
        }
    }

    pub async fn exit_when_received(mut self) {
        let status = self.received().await;
        git_engine::release_index_locks(LOCK_RELEASE_BUDGET);
        std::process::exit(status)
    }
}
