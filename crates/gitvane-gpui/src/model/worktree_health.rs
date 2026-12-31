use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use shared_errors::Error;
use shared_types::{RepositoryStatus, RepositoryUnavailableReason, WorktreeStateRead};

use super::unavailable_reason;
use crate::copy;
use crate::jobs::is_endpoint_unsupported;

const WORKTREE_RETRY_BASE: Duration = Duration::from_secs(2);
const WORKTREE_RETRY_CAP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeFailure {
    Unavailable(RepositoryUnavailableReason),
    Unreadable { detail: String },
    EndpointUnsupported,
}

impl WorktreeFailure {
    pub fn classify(error: &Error) -> Self {
        if is_endpoint_unsupported(error) {
            return Self::EndpointUnsupported;
        }
        match unavailable_reason(error) {
            Some(reason) if error.validation_reason().is_none() => Self::Unavailable(reason),
            _ => Self::Unreadable { detail: error.to_string() },
        }
    }

    pub fn of_read(read: WorktreeStateRead) -> Result<RepositoryStatus, Self> {
        match (read.state, read.unavailable_reason, read.error) {
            (Some(state), _, _) => match state.worktree.unavailable_reason {
                Some(reason) => Err(Self::Unavailable(reason.into())),
                None => Ok(state.status),
            },
            (None, Some(reason), _) => Err(Self::Unavailable(reason.into())),
            (None, None, Some(detail)) => Err(Self::Unreadable { detail }),
            (None, None, None) => Err(Self::Unreadable {
                detail: gitvane_core::remote_worktrees::WORKTREE_STATE_MISSING.to_owned(),
            }),
        }
    }

    pub fn reportable_detail(&self) -> Option<String> {
        match self {
            Self::Unreadable { detail } => Some(detail.clone()),
            Self::Unavailable(RepositoryUnavailableReason::PermissionDenied) => {
                Some(copy::PERMISSION_DENIED.as_str().to_owned())
            }
            Self::Unavailable(
                RepositoryUnavailableReason::InvalidRepository
                | RepositoryUnavailableReason::Missing,
            )
            | Self::EndpointUnsupported => None,
        }
    }

    pub fn unavailable_reason(&self) -> Option<RepositoryUnavailableReason> {
        match self {
            Self::Unavailable(reason) => Some(*reason),
            Self::Unreadable { .. } | Self::EndpointUnsupported => None,
        }
    }
}

fn retry_delay(attempts: u32) -> Duration {
    match 1u32.checked_shl(attempts.saturating_sub(1)) {
        Some(multiplier) => WORKTREE_RETRY_BASE.saturating_mul(multiplier).min(WORKTREE_RETRY_CAP),
        None => WORKTREE_RETRY_CAP,
    }
}

#[derive(Debug)]
struct Failing {
    attempts: u32,
    token: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryTicket {
    pub delay: Duration,
    pub token: u64,
}

#[derive(Debug, Default)]
pub struct WorktreeHealth {
    failing: BTreeMap<String, Failing>,
    reading: BTreeSet<String>,
    targets: BTreeSet<String>,
    issued: u64,
}

impl WorktreeHealth {
    pub fn is_target(&self, path: &str) -> bool {
        self.targets.contains(path)
    }

    pub fn begin_read(&mut self, path: &str) -> bool {
        self.reading.insert(path.to_owned())
    }

    pub fn finish_read(&mut self, path: &str) {
        self.reading.remove(path);
    }

    pub fn failed(&mut self, path: String) -> RetryTicket {
        self.issued = self.issued.saturating_add(1);
        let token = self.issued;
        let failing = self.failing.entry(path).or_insert(Failing { attempts: 0, token });
        failing.attempts = failing.attempts.saturating_add(1);
        failing.token = token;
        RetryTicket { delay: retry_delay(failing.attempts), token }
    }

    pub fn failed_all(&mut self, paths: Vec<String>) -> BTreeMap<Duration, Vec<(String, u64)>> {
        let mut by_delay: BTreeMap<Duration, Vec<(String, u64)>> = BTreeMap::new();
        for path in paths {
            let ticket = self.failed(path.clone());
            by_delay.entry(ticket.delay).or_default().push((path, ticket.token));
        }
        by_delay
    }

    pub fn reset(&mut self) -> Vec<String> {
        self.failing.clear();
        self.reading.clear();
        std::mem::take(&mut self.targets).into_iter().collect()
    }

    pub fn retry_due(&self, path: &str, token: u64) -> bool {
        self.failing.get(path).is_some_and(|failing| failing.token == token)
    }

    pub fn recovered(&mut self, path: &str) {
        self.failing.remove(path);
    }

    pub fn retarget(&mut self, listed: &[String]) -> Vec<String> {
        let current = listed.iter().cloned().collect::<BTreeSet<_>>();
        let departed = self.targets.difference(&current).cloned().collect::<Vec<_>>();
        for path in &departed {
            self.failing.remove(path);
        }
        self.targets = current;
        departed
    }
}
