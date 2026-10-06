use diesel::prelude::*;
use diesel::sql_types::{Integer, Text};
use shared_errors::{AgentRunError, Error, Result};

use crate::sql::worker::SqlStore;

const RECORD_KEY: i32 = 1;
const MAX_STATE_BYTES: usize = 1_048_576;

#[derive(QueryableByName)]
struct PoolStateRow {
    #[diesel(sql_type = Text)]
    state_json: String,
}

fn persistence() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

impl SqlStore {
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

    pub fn save_model_account_pool_state(&self, state_json: String) -> Result<()> {
        if state_json.is_empty() || state_json.len() > MAX_STATE_BYTES {
            return Err(persistence());
        }
        self.call_blocking(move |connection| {
            diesel::sql_query(
                "INSERT INTO model_account_pool_state (record_key, state_json) VALUES (?, ?) ON CONFLICT(record_key) DO UPDATE SET state_json = excluded.state_json",
            )
            .bind::<Integer, _>(RECORD_KEY)
            .bind::<Text, _>(state_json)
            .execute(connection)
            .map_err(|_| persistence())?;
            Ok(())
        })
    }
}
