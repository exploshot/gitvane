use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::path::PathBuf;

use crate::SqlStore;
use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::sql::error::map_backend_error;
use crate::sql::payload_bytes_of;
use crate::sql::schema::local_task_launch_profile;
use crate::sql::tables::LOCAL_TASK_LAUNCH_PROFILE_TABLE;

const SINGLETON: i32 = 1;
const VERSION: i32 = 1;
const OPERATION: &str = "local_task_launch_profile";
const TABLE: &str = LOCAL_TASK_LAUNCH_PROFILE_TABLE;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalTaskLaunchOverride {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment_allowlist: Vec<String>,
    pub guest_program: Option<String>,
    pub guest_arguments: Vec<String>,
    pub guest_environment_names: Vec<String>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = local_task_launch_profile)]
struct ProfileRow {
    singleton: i32,
    version: i32,
    payload: Vec<u8>,
}

#[derive(Insertable)]
#[diesel(table_name = local_task_launch_profile)]
struct NewProfileRow {
    singleton: i32,
    version: i32,
    payload: Vec<u8>,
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
    store.read_blocking(|connection| {
        let row: Option<ProfileRow> = local_task_launch_profile::table
            .select(ProfileRow::as_select())
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
        row.map(|row| {
            if row.singleton != SINGLETON
                || row.version != VERSION
                || row.payload.len() > DURABLE_RECORD_BUDGET_BYTES
            {
                return Err(invalid_profile());
            }
            serde_json::from_slice(&row.payload).map_err(|_| invalid_profile())
        })
        .transpose()
    })
}

pub fn put_local_task_launch_override(
    store: &SqlStore,
    profile: &LocalTaskLaunchOverride,
) -> Result<()> {
    let payload = serde_json::to_vec(profile).map_err(|_| invalid_profile())?;
    if payload.len() > DURABLE_RECORD_BUDGET_BYTES {
        return Err(invalid_profile());
    }
    store.write_blocking(payload_bytes_of(&payload)?, move |connection| {
        diesel::replace_into(local_task_launch_profile::table)
            .values(NewProfileRow { singleton: SINGLETON, version: VERSION, payload })
            .execute(connection)
            .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
        Ok(())
    })
}

pub fn clear_local_task_launch_override(store: &SqlStore) -> Result<()> {
    store.write_blocking(payload_bytes_of(&())?, |connection| {
        diesel::delete(local_task_launch_profile::table)
            .execute(connection)
            .map_err(|error| map_backend_error(OPERATION, TABLE, error))?;
        Ok(())
    })
}
