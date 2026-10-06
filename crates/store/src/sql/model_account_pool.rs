use diesel::prelude::*;
use diesel::sql_types::{Binary, Integer, Text};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountRegistry;

use crate::account_registry;
use crate::sql::error::write_transaction;
use crate::sql::tables::DURABLE_ACCOUNT_REGISTRY_TABLE;
use crate::sql::worker::SqlStore;

const RECORD_KEY: i32 = 1;
const MAX_STATE_BYTES: usize = 1_048_576;
const MODEL_ACCOUNT_POOL_TABLE: &str = "model_account_pool_state";

#[derive(QueryableByName)]
struct PoolStateRow {
    #[diesel(sql_type = Text)]
    state_json: String,
}

#[derive(QueryableByName)]
struct RegistryRow {
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

fn persistence() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

impl SqlStore {
    pub fn load_configured_account_registry(&self) -> Result<AccountRegistry> {
        self.call_blocking(|connection| {
            let rows: Vec<RegistryRow> =
                diesel::sql_query("SELECT payload FROM durable_account_registry")
                    .load(connection)
                    .map_err(|_| persistence())?;
            if rows.len() > 1 {
                return Err(persistence());
            }
            match rows.into_iter().next() {
                Some(row) => account_registry::decode(&row.payload),
                None => Ok(AccountRegistry::empty()),
            }
        })
    }

    pub fn load_model_account_pool_state(&self) -> Result<Option<String>> {
        self.call_blocking(|connection| {
            let rows: Vec<PoolStateRow> = diesel::sql_query(
                "SELECT state_json FROM model_account_pool_state WHERE record_key = ?",
            )
            .bind::<Integer, _>(RECORD_KEY)
            .load(connection)
            .map_err(|_| persistence())?;
            if rows.len() > 1 {
                return Err(persistence());
            }
            let state = rows.into_iter().next().map(|row| row.state_json);
            if state.as_ref().is_some_and(|value| value.len() > MAX_STATE_BYTES) {
                return Err(persistence());
            }
            Ok(state)
        })
    }

    pub fn compare_model_account_pool_state(
        &self,
        expected: Option<String>,
        state_json: String,
    ) -> Result<bool> {
        if state_json.is_empty() || state_json.len() > MAX_STATE_BYTES {
            return Err(persistence());
        }
        self.call_blocking(move |connection| {
            write_transaction(connection, "model_account_pool_compare", MODEL_ACCOUNT_POOL_TABLE, |connection| {
                let changed = match expected {
                    Some(previous) => diesel::sql_query(
                        "UPDATE model_account_pool_state SET state_json = ? WHERE record_key = ? AND state_json = ?",
                    )
                    .bind::<Text, _>(&state_json)
                    .bind::<Integer, _>(RECORD_KEY)
                    .bind::<Text, _>(previous)
                    .execute(connection),
                    None => diesel::sql_query(
                        "INSERT INTO model_account_pool_state (record_key, state_json) VALUES (?, ?) ON CONFLICT(record_key) DO NOTHING",
                    )
                    .bind::<Integer, _>(RECORD_KEY)
                    .bind::<Text, _>(&state_json)
                    .execute(connection),
                }
                .map_err(|_| persistence())?;
                Ok(changed == 1)
            })
        })
    }
}
