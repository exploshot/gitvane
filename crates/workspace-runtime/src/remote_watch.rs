use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use shared_errors::{Error, Result};
use shared_types::remote_protocol::{RemoteGrantId, RemoteIncarnationId, RemoteSessionId};
use tokio::sync::Notify;

use crate::repository_scope::{RepositoryAdmission, RepositoryScope};

const MAX_PENDING_INVALIDATIONS: usize = 4;
const SUBSCRIPTION_CLOSED: &str = "remote watch subscription is closed";
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteWatchOwner {
    pub session: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub grant: RemoteGrantId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteWatchBinding {
    pub owner: RemoteWatchOwner,
    pub epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteInvalidation {
    Changed { sequence: u64, ref_changes: Option<Vec<String>> },
    ResyncRequired { sequence: u64 },
}

struct QueueState {
    sequence: u64,
    events: VecDeque<RemoteInvalidation>,
    closed: bool,
}

pub struct RemoteWatchQueue {
    binding: RemoteWatchBinding,
    admission: Arc<RepositoryAdmission>,
    scope: Arc<RepositoryScope>,
    state: Mutex<QueueState>,
    changed: Notify,
}

impl RemoteWatchQueue {
    pub fn new(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        owner: RemoteWatchOwner,
    ) -> Result<Self> {
        scope.validate_repository_admission(&admission)?;
        let previous = NEXT_EPOCH
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| value.checked_add(1))
            .map_err(|_| invalid("remote watch epochs exhausted"))?;
        Ok(Self {
            binding: RemoteWatchBinding { owner, epoch: previous + 1 },
            admission,
            scope,
            state: Mutex::new(QueueState { sequence: 0, events: VecDeque::new(), closed: false }),
            changed: Notify::new(),
        })
    }

    pub fn binding(&self) -> &RemoteWatchBinding {
        &self.binding
    }

    pub fn publish(&self, binding: &RemoteWatchBinding) -> Result<()> {
        self.publish_changes(binding, None)
    }

    pub fn publish_changes(
        &self,
        binding: &RemoteWatchBinding,
        ref_changes: Option<Vec<String>>,
    ) -> Result<()> {
        self.validate_binding(binding)?;
        let mut state = self.lock()?;
        self.validate_admission(&mut state)?;
        if state.closed {
            return pending_resync(&state);
        }
        state.sequence = state
            .sequence
            .checked_add(1)
            .ok_or_else(|| invalid("remote watch sequence exhausted"))?;
        let sequence = state.sequence;
        if state.events.len() == MAX_PENDING_INVALIDATIONS {
            state.events.clear();
            state.events.push_back(RemoteInvalidation::Changed { sequence, ref_changes: None });
        } else {
            state.events.push_back(RemoteInvalidation::Changed { sequence, ref_changes });
        }
        drop(state);
        self.changed.notify_waiters();
        Ok(())
    }

    pub fn require_resync(&self, binding: &RemoteWatchBinding) -> Result<()> {
        self.validate_binding(binding)?;
        let mut state = self.lock()?;
        self.validate_admission(&mut state)?;
        if state.closed {
            return pending_resync(&state);
        }
        state.sequence = state
            .sequence
            .checked_add(1)
            .ok_or_else(|| invalid("remote watch sequence exhausted"))?;
        let sequence = state.sequence;
        state.events.clear();
        state.events.push_back(RemoteInvalidation::ResyncRequired { sequence });
        state.closed = true;
        drop(state);
        self.changed.notify_waiters();
        Ok(())
    }

    pub async fn next(&self, binding: &RemoteWatchBinding) -> Result<RemoteInvalidation> {
        self.validate_binding(binding)?;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let scope = Arc::clone(&self.scope);
                let admission = Arc::clone(&self.admission);
                let validation = tokio::task::spawn_blocking(move || {
                    scope.validate_repository_admission(&admission)
                })
                .await
                .map_err(|_| invalid("remote watch grant validation worker failed"))?;
                if let Err(error) = validation {
                    if admission_revoked(&error) {
                        self.close(binding)?;
                    }
                    return Err(error);
                }
                let mut state = self.lock()?;
                if let Some(event) = state.events.pop_front() {
                    return Ok(event);
                }
                if state.closed {
                    return Err(invalid(SUBSCRIPTION_CLOSED));
                }
            }
            notified.await;
        }
    }

    pub async fn next_coalesced(&self, binding: &RemoteWatchBinding) -> Result<RemoteInvalidation> {
        let mut latest = self.next(binding).await?;
        let mut state = self.lock()?;
        while let Some(event) = state.events.pop_front() {
            latest = merge_invalidations(latest, event);
        }
        Ok(latest)
    }

    pub async fn next_coalesced_after(
        &self,
        binding: &RemoteWatchBinding,
        previous_sequence: u64,
    ) -> Result<RemoteInvalidation> {
        match self.next_coalesced(binding).await? {
            RemoteInvalidation::Changed { ref_changes, .. } => {
                let sequence = previous_sequence
                    .checked_add(1)
                    .ok_or_else(|| invalid("remote watch sequence exhausted"))?;
                Ok(RemoteInvalidation::Changed { sequence, ref_changes })
            }
            resync => Ok(resync),
        }
    }

    pub fn close(&self, binding: &RemoteWatchBinding) -> Result<()> {
        self.validate_binding(binding)?;
        let mut state = self.lock()?;
        state.closed = true;
        state.events.clear();
        drop(state);
        self.changed.notify_waiters();
        Ok(())
    }

    fn validate_binding(&self, binding: &RemoteWatchBinding) -> Result<()> {
        if binding != &self.binding {
            return Err(invalid("remote watch ownership or epoch changed"));
        }
        Ok(())
    }

    fn validate_admission(&self, state: &mut QueueState) -> Result<()> {
        if let Err(error) = self.scope.validate_repository_admission(&self.admission) {
            if admission_revoked(&error) {
                state.closed = true;
                state.events.clear();
                self.changed.notify_waiters();
            }
            return Err(error);
        }
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, QueueState>> {
        self.state.lock().map_err(|_| invalid("remote watch state lock poisoned"))
    }
}

fn pending_resync(state: &QueueState) -> Result<()> {
    match state.events.back() {
        Some(RemoteInvalidation::ResyncRequired { .. }) => Ok(()),
        _ => Err(invalid(SUBSCRIPTION_CLOSED)),
    }
}

fn admission_revoked(error: &Error) -> bool {
    matches!(error, Error::RepositoryNotInSession { .. })
}

fn merge_invalidations(
    first: RemoteInvalidation,
    second: RemoteInvalidation,
) -> RemoteInvalidation {
    match (first, second) {
        (
            RemoteInvalidation::Changed { ref_changes: Some(first), .. },
            RemoteInvalidation::Changed { sequence, ref_changes: Some(second) },
        ) => {
            let changes: BTreeSet<_> = first.into_iter().chain(second).collect();
            RemoteInvalidation::Changed {
                sequence,
                ref_changes: Some(changes.into_iter().collect()),
            }
        }
        (RemoteInvalidation::Changed { .. }, RemoteInvalidation::Changed { sequence, .. }) => {
            RemoteInvalidation::Changed { sequence, ref_changes: None }
        }
        (_, RemoteInvalidation::ResyncRequired { sequence }) => {
            RemoteInvalidation::ResyncRequired { sequence }
        }
        (RemoteInvalidation::ResyncRequired { sequence }, _) => {
            RemoteInvalidation::ResyncRequired { sequence }
        }
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
