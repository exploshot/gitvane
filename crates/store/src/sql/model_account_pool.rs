use diesel::prelude::*;
use diesel::sql_types::{Binary, Integer, Text};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use shared_errors::{AccountRegistryRejection as Rejection, AgentRunError, Error, Result};
use shared_types::account_registry::{
    AccountId, AccountProfile, AccountRegistry, AccountSelection, RepositoryAccountOverride,
    ToolAccountSelection,
};

use crate::account_registry;
use crate::sql::error::write_transaction;
use crate::sql::tables::DURABLE_ACCOUNT_REGISTRY_TABLE;
use crate::sql::worker::SqlStore;

const RECORD_KEY: i32 = 1;
const MAX_STATE_BYTES: usize = 1_048_576;
const MODEL_ACCOUNT_POOL_TABLE: &str = "model_account_pool_state";
const REGISTRY_KEY: &str = "current";
const REGISTRY_ENCODING_VERSION: u8 = 1;
const FIELD_ACCOUNTS: &str = "accounts";
const REGISTRY_MUTATION_OPERATION: &str = "model_account_registry_mutation";

pub enum AccountRegistryMutation {
    Add(AccountProfile),
    Remove(AccountId),
    Reorder(Vec<AccountId>),
    SetEnabled { account: AccountId, enabled: bool },
    SetConcurrency { account: AccountId, concurrency_cap: usize },
}

#[derive(QueryableByName)]
struct PoolStateRow {
    #[diesel(sql_type = Text)]
    state_json: String,
}

#[derive(QueryableByName)]
struct RegistryRow {
    #[diesel(sql_type = Text)]
    record_key: String,
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

#[derive(Deserialize)]
struct PoolLeaseGuard {
    account_id: AccountId,
    generation: u64,
}

#[derive(Deserialize)]
struct PoolAccountGuard {
    account: PoolModelAccountGuard,
    held: usize,
}

#[derive(Deserialize)]
struct PoolModelAccountGuard {
    id: AccountId,
}

#[derive(Deserialize)]
struct PoolStateGuard {
    accounts: Vec<PoolAccountGuard>,
    leases: std::collections::HashMap<String, PoolLeaseGuard>,
}

fn ensure_account_idle(
    connection: &mut diesel::SqliteConnection,
    account: &AccountId,
) -> Result<()> {
    let rows: Vec<PoolStateRow> =
        diesel::sql_query("SELECT state_json FROM model_account_pool_state WHERE record_key = ?")
            .bind::<Integer, _>(RECORD_KEY)
            .load(connection)
            .map_err(|_| persistence())?;
    if rows.len() > 1 {
        return Err(persistence());
    }
    if let Some(row) = rows.into_iter().next() {
        if row.state_json.len() > MAX_STATE_BYTES {
            return Err(persistence());
        }
        let state: PoolStateGuard =
            serde_json::from_str(&row.state_json).map_err(|_| persistence())?;
        let held =
            state.accounts.iter().any(|entry| &entry.account.id == account && entry.held > 0);
        let leased = state.leases.values().any(|lease| &lease.account_id == account);
        if held || leased {
            return Err(refusal(Rejection::AccountInUse { account: account.as_str().to_owned() }));
        }
    }
    Ok(())
}

fn refusal(reason: Rejection) -> Error {
    Error::AccountRegistry { reason }
}

fn revision(payload: &[u8]) -> String {
    format!("{:x}", Sha256::digest(payload))
}

fn registry_rows(connection: &mut diesel::SqliteConnection) -> Result<Vec<RegistryRow>> {
    let rows: Vec<RegistryRow> =
        diesel::sql_query("SELECT record_key, payload FROM durable_account_registry")
            .load(connection)
            .map_err(|_| persistence())?;
    if rows.len() > 1 || rows.first().is_some_and(|row| row.record_key != REGISTRY_KEY) {
        return Err(persistence());
    }
    Ok(rows)
}

fn select_after_removal(
    selection: &AccountSelection,
    removed: &AccountId,
) -> Option<AccountSelection> {
    let mut remaining = selection.ordered_accounts().filter(|id| *id != removed).cloned();
    let default_account = remaining.next()?;
    Some(AccountSelection { default_account, fallbacks: remaining.collect() })
}

fn mutate_registry(
    registry: AccountRegistry,
    mutation: AccountRegistryMutation,
) -> Result<AccountRegistry> {
    let (mut accounts, mut global_selections, mut repository_overrides) = (
        registry.accounts().to_vec(),
        registry.global_selections().to_vec(),
        registry.repository_overrides().to_vec(),
    );
    match mutation {
        AccountRegistryMutation::Add(profile) => accounts.push(profile),
        AccountRegistryMutation::Remove(id) => {
            let original = accounts.len();
            accounts.retain(|account| account.id != id);
            if accounts.len() == original {
                return Err(refusal(Rejection::UnknownAccount {
                    field: FIELD_ACCOUNTS,
                    account: id.as_str().to_owned(),
                }));
            }
            global_selections = global_selections
                .into_iter()
                .filter_map(|entry| {
                    select_after_removal(&entry.selection, &id)
                        .map(|selection| ToolAccountSelection { tool: entry.tool, selection })
                })
                .collect();
            repository_overrides = repository_overrides
                .into_iter()
                .filter_map(|entry| {
                    select_after_removal(&entry.selection, &id).map(|selection| {
                        RepositoryAccountOverride {
                            repository: entry.repository,
                            tool: entry.tool,
                            selection,
                        }
                    })
                })
                .collect();
        }
        AccountRegistryMutation::Reorder(order) => {
            for (index, id) in order.iter().enumerate() {
                if order[..index].contains(id) {
                    return Err(refusal(Rejection::DuplicateEntry { field: FIELD_ACCOUNTS }));
                }
                if !accounts.iter().any(|account| &account.id == id) {
                    return Err(refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: id.as_str().to_owned(),
                    }));
                }
            }
            for account in &accounts {
                if !order.contains(&account.id) {
                    return Err(refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.id.as_str().to_owned(),
                    }));
                }
            }
            let mut reordered = Vec::with_capacity(accounts.len());
            for id in order {
                let index =
                    accounts.iter().position(|account| account.id == id).ok_or_else(|| {
                        refusal(Rejection::UnknownAccount {
                            field: FIELD_ACCOUNTS,
                            account: id.as_str().to_owned(),
                        })
                    })?;
                reordered.push(accounts.remove(index));
            }
            accounts = reordered;
        }
        AccountRegistryMutation::SetEnabled { account, enabled } => {
            let profile =
                accounts.iter_mut().find(|profile| profile.id == account).ok_or_else(|| {
                    refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.as_str().to_owned(),
                    })
                })?;
            profile.enabled = enabled;
        }
        AccountRegistryMutation::SetConcurrency { account, concurrency_cap } => {
            let profile =
                accounts.iter_mut().find(|profile| profile.id == account).ok_or_else(|| {
                    refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.as_str().to_owned(),
                    })
                })?;
            profile.concurrency_cap = concurrency_cap;
        }
    }
    AccountRegistry::new(accounts, global_selections, repository_overrides).map_err(refusal)
}

fn persistence() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

impl SqlStore {
    pub fn load_configured_account_registry(&self) -> Result<AccountRegistry> {
        self.load_configured_account_registry_revision().map(|(registry, _)| registry)
    }

    pub fn load_configured_account_registry_revision(&self) -> Result<(AccountRegistry, String)> {
        self.call_blocking(|connection| match registry_rows(connection)?.into_iter().next() {
            Some(row) => Ok((account_registry::decode(&row.payload)?, revision(&row.payload))),
            None => Ok((AccountRegistry::empty(), revision(&[]))),
        })
    }

    pub fn mutate_configured_account_registry(
        &self,
        expected_revision: String,
        mutation: AccountRegistryMutation,
    ) -> Result<String> {
        self.call_blocking(move |connection| {
            write_transaction(
                connection,
                REGISTRY_MUTATION_OPERATION,
                DURABLE_ACCOUNT_REGISTRY_TABLE,
                |connection| {
                    let row = registry_rows(connection)?.into_iter().next();
                    let current_revision = match &row {
                        Some(row) => revision(&row.payload),
                        None => revision(&[]),
                    };
                    if current_revision != expected_revision {
                        return Err(refusal(Rejection::RevisionConflict));
                    }
                    if let AccountRegistryMutation::Remove(account) = &mutation {
                        ensure_account_idle(connection, account)?;
                    }
                    let registry = match &row {
                        Some(row) => account_registry::decode(&row.payload)?,
                        None => AccountRegistry::empty(),
                    };
                    let next = mutate_registry(registry, mutation)?;
                    let mut payload = vec![REGISTRY_ENCODING_VERSION];
                    payload.extend(serde_json::to_vec(&next).map_err(|_| {
                        refusal(Rejection::EncodingUnavailable)
                    })?);
                    let changed = match row {
                        Some(row) => diesel::sql_query(
                            "UPDATE durable_account_registry SET payload = ? WHERE record_key = ? AND payload = ?",
                        )
                        .bind::<Binary, _>(&payload)
                        .bind::<Text, _>(REGISTRY_KEY)
                        .bind::<Binary, _>(&row.payload)
                        .execute(connection),
                        None => diesel::sql_query(
                            "INSERT INTO durable_account_registry (record_key, payload) VALUES (?, ?) ON CONFLICT(record_key) DO NOTHING",
                        )
                        .bind::<Text, _>(REGISTRY_KEY)
                        .bind::<Binary, _>(&payload)
                        .execute(connection),
                    }
                    .map_err(|_| persistence())?;
                    if changed != 1 {
                        return Err(refusal(Rejection::RevisionConflict));
                    }
                    if next.accounts().is_empty() {
                        diesel::sql_query(
                            "DELETE FROM model_account_pool_state WHERE record_key = ?",
                        )
                        .bind::<Integer, _>(RECORD_KEY)
                        .execute(connection)
                        .map_err(|_| persistence())?;
                    }
                    Ok(revision(&payload))
                },
            )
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
                let proposed: PoolStateGuard = serde_json::from_str(&state_json).map_err(|_| persistence())?;
                let prior = expected.as_ref().map(|value| serde_json::from_str::<PoolStateGuard>(value).map_err(|_| persistence())).transpose()?;
                let new_accounts: Vec<&AccountId> = proposed.leases.iter()
                    .filter(|(run_id, lease)| prior.as_ref().is_none_or(|state| state.leases.get(*run_id).is_none_or(|prior_lease| prior_lease.generation != lease.generation || prior_lease.account_id != lease.account_id)))
                    .map(|(_, lease)| &lease.account_id)
                    .collect();
                if !new_accounts.is_empty() {
                    let registry = registry_rows(connection)?.into_iter().next().ok_or_else(persistence)?;
                    let registry = account_registry::decode(&registry.payload)?;
                    if new_accounts.iter().any(|account| {
                        !registry.accounts().iter().any(|profile| {
                            &profile.id == *account
                                && profile.enabled
                                && proposed.leases.values().filter(|lease| lease.account_id == profile.id).count() <= profile.concurrency_cap
                        })
                    }) {
                        return Err(Error::AgentRun { reason: AgentRunError::PoolNoAccounts });
                    }
                }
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
