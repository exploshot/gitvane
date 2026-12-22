use std::sync::{Arc, Mutex, MutexGuard};

use shared_errors::{Error, Result};

use super::Engine;
use crate::error::store_failure;

const RESILIENT_ENGINE_SUBJECT: &str = "resilient_engine";

enum Slot {
    Open(Arc<Engine>),
    Discarded,
    Closed,
}

pub(crate) struct ResilientEngine {
    slot: Mutex<Slot>,
    discardable: bool,
}

impl ResilientEngine {
    pub(crate) fn new(engine: Arc<Engine>) -> Self {
        Self { slot: Mutex::new(Slot::Open(engine)), discardable: true }
    }

    pub(crate) fn permanent(engine: Arc<Engine>) -> Self {
        Self { slot: Mutex::new(Slot::Open(engine)), discardable: false }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Slot>> {
        self.slot
            .lock()
            .map_err(|error| store_failure("open", RESILIENT_ENGINE_SUBJECT, &error.to_string()))
    }

    pub(crate) fn get(&self, open: impl FnOnce() -> Result<Arc<Engine>>) -> Result<Arc<Engine>> {
        let mut slot = self.lock()?;
        match &*slot {
            Slot::Open(engine) => Ok(Arc::clone(engine)),
            Slot::Closed => Err(Error::StoreClosed),
            Slot::Discarded => {
                let engine = open()?;
                *slot = Slot::Open(Arc::clone(&engine));
                Ok(engine)
            }
        }
    }

    pub(crate) fn discard(&self, failed: &Arc<Engine>) -> Result<()> {
        let mut slot = self.lock()?;
        if matches!(&*slot, Slot::Open(current) if Arc::ptr_eq(current, failed)) {
            *slot = Slot::Discarded;
        }
        Ok(())
    }

    pub(crate) fn run_with<T>(
        &self,
        open: impl FnOnce() -> Result<Arc<Engine>>,
        operation: impl FnOnce(&Engine) -> Result<T>,
        on_discard: impl FnOnce(&Arc<Engine>) -> Result<()>,
    ) -> Result<T> {
        let engine = self.get(open)?;
        let outcome = operation(&engine);
        if self.discardable && matches!(&outcome, Err(Error::Store { .. })) && engine.is_damaged() {
            let _ = self.discard(&engine);
            let _ = on_discard(&engine);
        }
        outcome
    }

    pub(crate) fn run<T>(
        &self,
        open: impl FnOnce() -> Result<Arc<Engine>>,
        operation: impl FnOnce(&Engine) -> Result<T>,
    ) -> Result<T> {
        self.run_with(open, operation, |_| Ok(()))
    }

    pub(crate) fn run_permanent<T>(
        &self,
        operation: impl FnOnce(&Engine) -> Result<T>,
    ) -> Result<T> {
        let slot = self.lock()?;
        let engine = match &*slot {
            Slot::Open(engine) => Arc::clone(engine),
            Slot::Closed | Slot::Discarded => return Err(Error::StoreClosed),
        };
        drop(slot);
        operation(&engine)
    }

    pub(crate) fn close(&self) -> Result<Option<Arc<Engine>>> {
        match std::mem::replace(&mut *self.lock()?, Slot::Closed) {
            Slot::Open(engine) => Ok(Some(engine)),
            Slot::Discarded | Slot::Closed => Ok(None),
        }
    }
}
