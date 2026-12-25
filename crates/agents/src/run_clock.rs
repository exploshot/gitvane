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
    working: usize,
    interrupted: bool,
    since: Option<Instant>,
    ended: Duration,
}

#[derive(Default)]
pub struct RunClock(watch::Sender<UserWaits>);

impl UserWaits {
    fn start_pause(&mut self) {
        if self.open > 0 && self.working == 0 && !self.interrupted && self.since.is_none() {
            self.since = Some(Instant::now());
        }
    }

    fn stop_pause(&mut self) {
        if let Some(since) = self.since.take() {
            self.ended += since.elapsed();
        }
    }

    fn begin_work(&mut self) {
        self.working += 1;
        if self.open > 0 {
            self.interrupted = true;
            self.stop_pause();
        }
    }
}

impl RunClock {
    pub fn tool_call(self: &Arc<Self>) -> RunCall {
        self.0.send_modify(UserWaits::begin_work);
        RunCall(Arc::clone(self))
    }

    pub fn wait_for_user(self: &Arc<Self>) -> UserWait {
        self.0.send_modify(|waits| {
            waits.open += 1;
            waits.start_pause();
        });
        UserWait(Arc::clone(self))
    }

    pub async fn expired(&self, started: Instant, limit: Duration) {
        let allowance = longest_run(limit).saturating_sub(limit);
        let mut changes = self.0.subscribe();
        loop {
            let paused = {
                let waits = changes.borrow_and_update();
                if waits.since.is_some() { allowance } else { waits.ended.min(allowance) }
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
            if waits.open == 0 {
                waits.stop_pause();
                waits.interrupted = false;
            }
        });
    }
}

pub struct RunCall(Arc<RunClock>);

impl RunCall {
    pub fn wait_for_user(&mut self) -> CallUserWait<'_> {
        self.0.0.send_modify(|waits| waits.working -= 1);
        let wait = self.0.wait_for_user();
        CallUserWait { call: self, _wait: wait }
    }
}

impl Drop for RunCall {
    fn drop(&mut self) {
        self.0.0.send_modify(|waits| {
            waits.working -= 1;
            waits.start_pause();
        });
    }
}

pub struct CallUserWait<'a> {
    call: &'a mut RunCall,
    _wait: UserWait,
}

impl Drop for CallUserWait<'_> {
    fn drop(&mut self) {
        self.call.0.0.send_modify(UserWaits::begin_work);
    }
}
