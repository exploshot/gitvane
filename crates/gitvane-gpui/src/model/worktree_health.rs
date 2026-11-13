use std::collections::BTreeMap;
use std::time::Duration;

use shared_errors::Error;
use shared_types::RepositoryUnavailableReason;

use super::unavailable_reason;

pub const WORKTREE_RETRY_BASE: Duration = Duration::from_secs(2);
pub const WORKTREE_RETRY_CAP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeFailure {
    Gone,
    Unavailable(RepositoryUnavailableReason),
    Unreadable(String),
}

impl WorktreeFailure {
    pub fn classify(error: &Error, gone_from_disk: bool) -> Self {
        if gone_from_disk {
            return Self::Gone;
        }
        match unavailable_reason(error) {
            Some(reason) => Self::Unavailable(reason),
            None => Self::Unreadable(error.to_string()),
        }
    }
}

pub fn retry_delay(attempts: u32) -> Duration {
    match 1u32.checked_shl(attempts.saturating_sub(1)) {
        Some(multiplier) => WORKTREE_RETRY_BASE.saturating_mul(multiplier).min(WORKTREE_RETRY_CAP),
        None => WORKTREE_RETRY_CAP,
    }
}

#[derive(Debug, Default)]
struct Failing {
    attempts: u32,
    retry_pending: bool,
}

#[derive(Debug, Default)]
pub struct WorktreeHealth {
    failing: BTreeMap<String, Failing>,
}

impl WorktreeHealth {
    pub fn is_failing(&self, path: &str) -> bool {
        self.failing.contains_key(path)
    }

    pub fn awaiting_retry(&self, path: &str) -> bool {
        self.failing.get(path).is_some_and(|failing| failing.retry_pending)
    }

    pub fn failed(&mut self, path: String) -> Duration {
        let failing = self.failing.entry(path).or_default();
        failing.attempts = failing.attempts.saturating_add(1);
        failing.retry_pending = true;
        retry_delay(failing.attempts)
    }

    pub fn retry_due(&mut self, path: &str) -> bool {
        match self.failing.get_mut(path) {
            Some(failing) if failing.retry_pending => {
                failing.retry_pending = false;
                true
            }
            Some(_) | None => false,
        }
    }

    pub fn recovered(&mut self, path: &str) -> bool {
        self.failing.remove(path).is_some()
    }

    pub fn forget_unlisted(&mut self, listed: &[String]) -> Vec<String> {
        let gone =
            self.failing.keys().filter(|path| !listed.contains(path)).cloned().collect::<Vec<_>>();
        for path in &gone {
            self.failing.remove(path);
        }
        gone
    }
}
