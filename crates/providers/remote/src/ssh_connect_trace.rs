use crate::ssh_bootstrap::READY_LIMIT;
use crate::ssh_connect::{AUTH_LIMIT, CLEANUP_OBSERVATION, TUNNEL_START};
use crate::ssh_staging::{OPERATION_LIMIT, PREPARATION_LIMIT};
use shared_errors::{
    RemoteConnectDiagnostics, RemoteConnectError as Error, RemoteConnectPhase as Phase,
    SshTunnelError,
};
use shared_types::remote_connect::MILLIS_PER_SECOND;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

const FIRST_PHASE: Phase = Phase::Capability;

#[derive(Clone)]
pub(crate) struct ConnectTrace {
    host: String,
    current: Arc<watch::Sender<Phase>>,
}

pub(crate) struct PhaseSpan<'a> {
    trace: &'a ConnectTrace,
    phase: Phase,
    started: Instant,
}

impl ConnectTrace {
    pub(crate) fn new(host: &str) -> Self {
        Self { host: host.to_owned(), current: Arc::new(watch::Sender::new(FIRST_PHASE)) }
    }

    pub(crate) fn begin(&self, phase: Phase) -> PhaseSpan<'_> {
        self.current.send_replace(phase);
        tracing::info!(host = %self.host, phase = ?phase, "remote connect phase started");
        PhaseSpan { trace: self, phase, started: Instant::now() }
    }

    pub(crate) async fn step<T>(
        &self,
        phase: Phase,
        work: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let span = self.begin(phase);
        match work.await {
            Ok(value) => {
                span.succeed();
                Ok(value)
            }
            Err(error) => Err(span.fail(error)),
        }
    }

    pub(crate) fn attempt_timeout(&self, budget: Duration) -> Error {
        let phase = *self.current.borrow();
        let error = Error::Timeout { phase };
        tracing::warn!(
            host = %self.host,
            phase = ?phase,
            elapsed_ms = millis(budget),
            budget_ms = millis(budget),
            code = error.typed_code_class().0,
            "remote connect attempt timed out"
        );
        error.diagnosed(RemoteConnectDiagnostics {
            host: self.host.clone(),
            elapsed: budget,
            budget: Some(budget),
        })
    }
}

impl PhaseSpan<'_> {
    pub(crate) fn succeed(self) {
        tracing::info!(
            host = %self.trace.host,
            phase = ?self.phase,
            elapsed_ms = millis(self.started.elapsed()),
            "remote connect phase finished"
        );
    }

    pub(crate) fn fail(self, error: Error) -> Error {
        let elapsed = self.started.elapsed();
        let budget = budget_of(&error);
        let code = error.typed_code_class().0;
        if error.is_timeout() {
            tracing::warn!(
                host = %self.trace.host,
                phase = ?self.phase,
                elapsed_ms = millis(elapsed),
                budget_ms = budget.map(millis),
                code,
                "remote connect phase timed out"
            );
        } else {
            tracing::warn!(
                host = %self.trace.host,
                phase = ?self.phase,
                elapsed_ms = millis(elapsed),
                code,
                cause = %error,
                "remote connect phase failed"
            );
        }
        error.diagnosed(RemoteConnectDiagnostics { host: self.trace.host.clone(), elapsed, budget })
    }
}

fn millis(duration: Duration) -> u64 {
    duration
        .as_secs()
        .saturating_mul(MILLIS_PER_SECOND)
        .saturating_add(u64::from(duration.subsec_millis()))
}

fn budget_of(error: &Error) -> Option<Duration> {
    match error.without_diagnostics() {
        Error::Timeout { phase } => phase_budget(*phase),
        Error::Tunnel(SshTunnelError::StartTimeout) => Some(TUNNEL_START),
        Error::CleanupFailed { primary, .. } => budget_of(primary),
        Error::StagingCleanup { source, .. } => budget_of(source),
        _ => None,
    }
}

fn phase_budget(phase: Phase) -> Option<Duration> {
    match phase {
        Phase::Capability => Some(OPERATION_LIMIT),
        Phase::Preparation => Some(PREPARATION_LIMIT),
        Phase::Launch => Some(READY_LIMIT),
        Phase::Tunnel => Some(TUNNEL_START),
        Phase::Authentication => Some(AUTH_LIMIT),
        Phase::Shutdown => Some(CLEANUP_OBSERVATION),
        Phase::Upload | Phase::Catalog => None,
    }
}
