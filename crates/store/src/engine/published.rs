use std::sync::Mutex;

use shared_errors::Error;
use tokio::sync::watch;

use super::{keyspace::RecordVersion, table::ENGINE_SUBJECT};
use crate::error::store_failure;

pub(super) struct PublishedCounter(Mutex<Option<watch::Sender<RecordVersion>>>);

impl PublishedCounter {
    pub(super) fn new(sender: watch::Sender<RecordVersion>) -> Self {
        Self(Mutex::new(Some(sender)))
    }

    pub(super) fn advance(&self, counter: RecordVersion) -> Result<(), Error> {
        if let Some(sender) = self.lock()?.as_ref() {
            sender.send_if_modified(|current| {
                let advanced = counter > *current;
                if advanced {
                    *current = counter;
                }
                advanced
            });
        }
        Ok(())
    }

    pub(super) fn close(&self) -> Result<(), Error> {
        drop(self.lock()?.take());
        Ok(())
    }

    fn lock(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<watch::Sender<RecordVersion>>>, Error> {
        self.0.lock().map_err(|_| store_failure("publish", ENGINE_SUBJECT, "publisher poisoned"))
    }
}
