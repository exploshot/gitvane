use crate::MAX_WORKER_PROCESS_RUNTIME;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

pub const MAX_RUN_USER_WAIT: Duration = Duration::from_secs(30 * 60);

pub fn longest_run(limit: Duration) -> Duration {
    limit.saturating_add(MAX_RUN_USER_WAIT).min(MAX_WORKER_PROCESS_RUNTIME)
}

#[derive(Default)]
struct UserWaits {
    open: usize,
    since: Option<Instant>,
    ended: Duration,
}

#[derive(Default)]
pub struct RunClock(watch::Sender<UserWaits>);

impl RunClock {
    pub fn wait_for_user(self: &Arc<Self>) -> UserWait {
        self.0.send_modify(|waits| {
            if waits.open == 0 {
                waits.since = Some(Instant::now());
            }
            waits.open += 1;
        });
        UserWait(Arc::clone(self))
    }

    pub async fn expired(&self, started: Instant, limit: Duration) {
        let allowance = longest_run(limit).saturating_sub(limit);
        let mut changes = self.0.subscribe();
        loop {
            let paused = {
                let waits = changes.borrow_and_update();
                if waits.open == 0 { waits.ended.min(allowance) } else { allowance }
            };
            tokio::select! {
                biased;
                () = tokio::time::sleep_until(started + limit + paused) => return,
                Ok(()) = changes.changed() => {}
            }
        }
    }
}

pub struct UserWait(Arc<RunClock>);

impl Drop for UserWait {
    fn drop(&mut self) {
        self.0.0.send_modify(|waits| {
            waits.open -= 1;
            if waits.open == 0
                && let Some(since) = waits.since.take()
            {
                waits.ended += since.elapsed();
            }
        });
    }
}
