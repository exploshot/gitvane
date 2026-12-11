use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};

use crate::SqlStore;
use crate::engine::{LOCAL_TASK_LAUNCH_PROFILE, RecordKey};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalTaskLaunchOverride {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment_allowlist: Vec<String>,
    pub guest_program: Option<String>,
    pub guest_arguments: Vec<String>,
    pub guest_environment_names: Vec<String>,
}

fn invalid_profile() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

pub fn load_local_task_launch_override(
    store: &SqlStore,
) -> Result<Option<LocalTaskLaunchOverride>> {
    Ok(store
        .durable()
        .get(&LOCAL_TASK_LAUNCH_PROFILE, &RecordKey::new())
        .map_err(|_| invalid_profile())?
        .map(|record| record.value))
}

pub fn put_local_task_launch_override(
    store: &SqlStore,
    profile: &LocalTaskLaunchOverride,
) -> Result<()> {
    store.durable().put(&LOCAL_TASK_LAUNCH_PROFILE, &RecordKey::new(), profile)
}

pub fn clear_local_task_launch_override(store: &SqlStore) -> Result<()> {
    store.durable().delete_if_present(&LOCAL_TASK_LAUNCH_PROFILE, &RecordKey::new())?;
    Ok(())
}
