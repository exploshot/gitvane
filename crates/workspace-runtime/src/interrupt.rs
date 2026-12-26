use shared_errors::{Error, Result};
use tokio::signal::unix::{Signal, SignalKind, signal};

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
        git_engine::finish_open_changes();
        std::process::exit(status)
    }

    pub async fn exit_unless_completed(mut self, report: impl FnOnce() + Send + 'static) {
        let mut status = self.received().await;
        git_engine::finish_open_changes();
        if git_engine::completed_while_ending() {
            status = self.received().await;
        }
        tokio::select! {
            _ = tokio::task::spawn_blocking(report) => {}
            again = self.received() => status = again,
        }
        std::process::exit(status)
    }
}

pub async fn wait_if_ending() {
    if git_engine::is_ending() && !git_engine::completed_while_ending() {
        std::future::pending::<()>().await;
    }
}
