use std::collections::BTreeSet;
use std::convert::Infallible;
use std::time::Duration;

use daemon_binding::DaemonReadBinding;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use shared_errors::{AgentRunError, Error, RunHostUnavailableReason};

const TICK_INTERVAL: Duration = Duration::from_secs(30);
const TICK_FAILED: &str = "build window tick failed";
const BUILD_START_FAILED: &str = "build window could not start a queued build";
const BUILD_STARTED: &str = "build window started a queued build";

pub(crate) async fn run(binding: DaemonReadBinding) -> Infallible {
    let mut ticker = tokio::time::interval(TICK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut previous_error = None;
    let mut reported = BTreeSet::new();
    let mut ticks = FuturesUnordered::new();
    loop {
        let outcome = tokio::select! {
            _ = ticker.tick() => {
                ticks.push(binding.run_due_builds(&jiff::Timestamp::now));
                continue;
            }
            Some(outcome) = ticks.next() => outcome,
        };
        match outcome {
            Ok(report) => {
                previous_error = None;
                for execution in &report.started {
                    eprintln!("{BUILD_STARTED}: {}", execution.id);
                }
                let failures = report
                    .failures
                    .iter()
                    .filter(|failure| !is_isolation_unavailable(&failure.error))
                    .map(ToString::to_string);
                let stopped =
                    report.stopped.iter().map(|stop| format!("{}: {:?}", stop.title, stop.reason));
                for line in failures.chain(stopped) {
                    if reported.insert(line.clone()) {
                        eprintln!("{BUILD_START_FAILED}: {line}");
                    }
                }
            }
            Err(error) => {
                if should_log_tick_error(&mut previous_error, &error) {
                    eprintln!("{TICK_FAILED}: {error}");
                }
            }
        }
    }
}

fn is_isolation_unavailable(error: &Error) -> bool {
    matches!(error, Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
}

fn should_log_tick_error(previous: &mut Option<String>, error: &Error) -> bool {
    if matches!(
        error,
        Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::Starting }
    ) {
        *previous = None;
        return false;
    }
    let message = error.to_string();
    let changed = previous.as_ref() != Some(&message);
    *previous = Some(message);
    changed
}
