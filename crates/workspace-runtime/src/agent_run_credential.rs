use agents::microvm::session::SelectedCliProfile;
use serde::{Deserialize, Serialize};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::agent_runtime::{AgentRunId, RunState};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::sync::atomic::{Ordering, compiler_fence};
use std::sync::{Arc, Mutex, MutexGuard};
use store::SqlStore;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InjectedCredential {
    cli: String,
    payload: Vec<u8>,
}

impl InjectedCredential {
    pub fn from_profile(profile: &SelectedCliProfile) -> Self {
        Self { cli: profile.cli().to_owned(), payload: profile.payload().to_vec() }
    }

    pub fn into_profile(mut self) -> Result<SelectedCliProfile> {
        SelectedCliProfile::new(std::mem::take(&mut self.cli), std::mem::take(&mut self.payload))
    }
}

impl fmt::Debug for InjectedCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("InjectedCredential").field("cli", &self.cli).finish_non_exhaustive()
    }
}

impl Drop for InjectedCredential {
    fn drop(&mut self) {
        self.payload.fill(0);
        compiler_fence(Ordering::SeqCst);
        std::hint::black_box(&self.payload);
    }
}

#[derive(Clone)]
struct InjectedRun {
    profile: SelectedCliProfile,
    tool: AccountToolKind,
    account: AccountId,
}

#[derive(Clone, Default)]
pub struct InjectedCredentials {
    profiles: Arc<Mutex<HashMap<AgentRunId, InjectedRun>>>,
}

impl InjectedCredentials {
    pub fn observing(store: &SqlStore) -> Result<Self> {
        let credentials = Self::default();
        let observed = credentials.clone();
        store.observe_run_states(move |run_id, state| match state {
            RunState::Completed
            | RunState::Failed
            | RunState::Cancelled
            | RunState::RecoveryBlocked => observed.forget(run_id),
            _ => Ok(()),
        })?;
        Ok(credentials)
    }

    pub fn insert_if_absent(
        &self,
        run_id: AgentRunId,
        profile: SelectedCliProfile,
        tool: AccountToolKind,
        account: AccountId,
    ) -> Result<bool> {
        Ok(match self.lock()?.entry(run_id) {
            Entry::Vacant(slot) => {
                slot.insert(InjectedRun { profile, tool, account });
                true
            }
            Entry::Occupied(_) => false,
        })
    }

    pub fn get(&self, run_id: AgentRunId) -> Result<Option<SelectedCliProfile>> {
        Ok(self.lock()?.get(&run_id).map(|run| run.profile.clone()))
    }

    pub fn egress(&self, run_id: AgentRunId) -> Result<Option<(AccountToolKind, AccountId)>> {
        Ok(self.lock()?.get(&run_id).map(|run| (run.tool, run.account.clone())))
    }

    pub fn forget(&self, run_id: AgentRunId) -> Result<()> {
        self.lock()?.remove(&run_id);
        Ok(())
    }

    pub fn holds(&self, run_id: AgentRunId) -> Result<bool> {
        Ok(self.lock()?.contains_key(&run_id))
    }

    fn lock(&self) -> Result<MutexGuard<'_, HashMap<AgentRunId, InjectedRun>>> {
        self.profiles.lock().map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })
    }
}
