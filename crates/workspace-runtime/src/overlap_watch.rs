use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use shared_errors::Error;

use crate::repository_watch::RepositoryWatchEvent;

const INITIAL_EPOCH: u64 = 0;
const EPOCH_STEP: u64 = 1;
const STATE_UNAVAILABLE: &str = "overlap watch state is unavailable";
const EPOCH_EXHAUSTED: &str = "overlap watch epoch is exhausted";

#[derive(Default)]
pub struct OverlapWatchEpochs {
    epochs: Mutex<HashMap<String, u64>>,
}

impl OverlapWatchEpochs {
    pub fn advance_event(
        &self,
        event: &RepositoryWatchEvent,
        cancel_active: impl FnOnce() -> Result<(), Error>,
    ) -> Result<Option<u64>, Error> {
        let epoch = self.advance(&event.repo_path)?;
        if event.error.is_some() || event.unavailable_reason.is_some() {
            self.publish_if_latest(&event.repo_path, epoch, cancel_active)?;
            Ok(None)
        } else {
            Ok(Some(epoch))
        }
    }

    pub fn advance(&self, repo_path: &str) -> Result<u64, Error> {
        let mut epochs =
            self.epochs.lock().map_err(|_| Error::Ipc { detail: STATE_UNAVAILABLE.to_owned() })?;
        let current = epochs.entry(repo_path.to_owned()).or_insert(INITIAL_EPOCH);
        *current = current
            .checked_add(EPOCH_STEP)
            .ok_or_else(|| Error::Ipc { detail: EPOCH_EXHAUSTED.to_owned() })?;
        Ok(*current)
    }

    pub async fn begin_replacement(
        &self,
        repo_path: &str,
        epoch: u64,
        delay: Duration,
        cancel_active: impl FnOnce() -> Result<(), Error>,
    ) -> Result<bool, Error> {
        tokio::time::sleep(delay).await;
        self.publish_if_latest(repo_path, epoch, cancel_active)
    }

    pub fn publish_if_latest(
        &self,
        repo_path: &str,
        epoch: u64,
        publish: impl FnOnce() -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let epochs =
            self.epochs.lock().map_err(|_| Error::Ipc { detail: STATE_UNAVAILABLE.to_owned() })?;
        if epochs.get(repo_path) != Some(&epoch) {
            return Ok(false);
        }
        publish()?;
        Ok(true)
    }
}
