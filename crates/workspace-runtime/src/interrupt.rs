use shared_errors::{Error, Result};
use tokio::signal::unix::{Signal, SignalKind, signal};

const EXIT_HUNG_UP: i32 = 129;
const EXIT_INTERRUPTED: i32 = 130;
const EXIT_TERMINATED: i32 = 143;

pub struct Signals {
    interrupt: Signal,
    terminate: Signal,
    hangup: Option<Signal>,
}

impl Signals {
    pub fn listen() -> Result<Self> {
        let on = |kind| signal(kind).map_err(|error| Error::Ipc { detail: error.to_string() });
        Ok(Self {
            interrupt: on(SignalKind::interrupt())?,
            terminate: on(SignalKind::terminate())?,
            hangup: (!is_ignored(libc::SIGHUP)?).then(|| on(SignalKind::hangup())).transpose()?,
        })
    }

    pub async fn received(&mut self) -> i32 {
        tokio::select! {
            _ = self.interrupt.recv() => EXIT_INTERRUPTED,
            _ = self.terminate.recv() => EXIT_TERMINATED,
            _ = hung_up(&mut self.hangup) => EXIT_HUNG_UP,
        }
    }

    pub async fn exit_when_received(mut self) {
        let status = self.received().await;
        git_engine::finish_open_changes();
        std::process::exit(status)
    }

    pub async fn exit_unless_completed(mut self, report: impl FnOnce() -> bool + Send + 'static) {
        let mut status = self.received().await;
        git_engine::finish_open_changes();
        if git_engine::completed_while_ending() {
            status = self.received().await;
        }
        let reported = tokio::select! {
            reported = tokio::task::spawn_blocking(report) => !matches!(reported, Ok(false)),
            again = self.received() => std::process::exit(again),
        };
        if !reported {
            status = self.received().await;
        }
        std::process::exit(status)
    }
}

fn is_ignored(number: libc::c_int) -> Result<bool> {
    let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
    if unsafe { libc::sigaction(number, std::ptr::null(), &raw mut action) } != 0 {
        return Err(Error::Ipc { detail: std::io::Error::last_os_error().to_string() });
    }
    Ok(action.sa_sigaction == libc::SIG_IGN)
}

async fn hung_up(signal: &mut Option<Signal>) {
    match signal {
        Some(signal) => {
            signal.recv().await;
        }
        None => std::future::pending().await,
    }
}

pub async fn wait_if_ending() {
    if git_engine::is_ending() && !git_engine::completed_while_ending() {
        std::future::pending::<()>().await;
    }
}
