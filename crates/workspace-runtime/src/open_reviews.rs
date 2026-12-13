use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use shared_errors::{Error, Result};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;

use crate::pull_request_snapshot::SnapshotFuture;
use crate::pull_request_sync_coordinator::SnapshotBudgetEnforcer;

const OPEN_REVIEWS_POISONED: &str = "open review registry is poisoned";
const OPEN_REVIEWS_TABLE: &str = "open_reviews";
const REVIEW_NOT_OPEN: &str = "review stream was never opened";

#[derive(Default)]
pub struct OpenReviews(Mutex<HashMap<PullRequestSnapshotKey, usize>>);

impl OpenReviews {
    pub fn keys(&self) -> Result<HashSet<PullRequestSnapshotKey>> {
        Ok(self.locked()?.keys().cloned().collect())
    }

    pub fn register(&self, key: PullRequestSnapshotKey) -> Result<()> {
        *self.locked()?.entry(key).or_default() += 1;
        Ok(())
    }

    pub fn release(&self, key: &PullRequestSnapshotKey) -> Result<bool> {
        let mut open = self.locked()?;
        let Some(count) = open.get_mut(key) else {
            return Err(Error::RecordNotFound {
                table: OPEN_REVIEWS_TABLE,
                detail: REVIEW_NOT_OPEN.to_owned(),
            });
        };
        *count -= 1;
        let last = *count == 0;
        if last {
            open.remove(key);
        }
        Ok(last)
    }

    fn locked(&self) -> Result<MutexGuard<'_, HashMap<PullRequestSnapshotKey, usize>>> {
        self.0.lock().map_err(|_| Error::Validation { reason: OPEN_REVIEWS_POISONED.to_owned() })
    }
}

pub struct OpenReviewEnforcer<E> {
    pub inner: E,
    pub open_reviews: Arc<OpenReviews>,
}

impl<E: SnapshotBudgetEnforcer> SnapshotBudgetEnforcer for OpenReviewEnforcer<E> {
    fn enforce(&self, mut open: HashSet<PullRequestSnapshotKey>) -> SnapshotFuture<'_, ()> {
        Box::pin(async move {
            open.extend(self.open_reviews.keys()?);
            self.inner.enforce(open).await
        })
    }
}
