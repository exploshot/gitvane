use std::convert::Infallible;
use std::time::Duration;

use daemon_binding::DaemonReadBinding;

const TICK_INTERVAL: Duration = Duration::from_secs(30);
const TICK_FAILED: &str = "build window tick failed";
const BUILD_START_FAILED: &str = "build window could not start a queued build";
const BUILD_STARTED: &str = "build window started a queued build";

pub(crate) async fn run(binding: &DaemonReadBinding) -> Infallible {
    let mut ticker = tokio::time::interval(TICK_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        match binding.run_due_builds(jiff::Timestamp::now()).await {
            Ok(report) => {
                for execution in &report.started {
                    eprintln!("{BUILD_STARTED}: {}", execution.id);
                }
                for failure in &report.failures {
                    eprintln!("{BUILD_START_FAILED}: {failure}");
                }
            }
            Err(error) => eprintln!("{TICK_FAILED}: {error}"),
        }
    }
}
