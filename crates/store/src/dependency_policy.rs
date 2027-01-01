use shared_errors::{Error, Result};
use shared_types::{
    DependencyPolicyState, MAX_POLICIES_PER_REPOSITORY, MAX_POLICY_FIELD_BYTES,
    MAX_POLICY_REASON_BYTES,
};
use text_sources::copy;

use crate::SqlStore;
use crate::engine::{DEPENDENCY_POLICIES, RecordKey};

fn validate(state: &DependencyPolicyState) -> Result<()> {
    if state.policies.len() > MAX_POLICIES_PER_REPOSITORY {
        return Err(Error::Validation { reason: copy::TOO_MANY_POLICIES.to_owned() });
    }
    if !state.cooldown.is_valid() {
        return Err(Error::Validation { reason: copy::INVALID_COOLDOWN.to_owned() });
    }
    let oversized = state.policies.iter().any(|policy| {
        policy.reason.len() > MAX_POLICY_REASON_BYTES
            || [&policy.package, &policy.version, &policy.set_by]
                .into_iter()
                .chain(
                    [&policy.manifest, &policy.next_version, &policy.advisory]
                        .into_iter()
                        .flatten(),
                )
                .any(|field| field.len() > MAX_POLICY_FIELD_BYTES)
    });
    if oversized {
        return Err(Error::Validation { reason: copy::OVERSIZED_POLICY.to_owned() });
    }
    Ok(())
}

pub fn get_dependency_policy_state(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<DependencyPolicyState> {
    let key = RecordKey::new().text(repository_identity);
    match store.durable().snapshot()?.get(&DEPENDENCY_POLICIES, &key)? {
        Some(record) => Ok(record.value),
        None => Ok(DependencyPolicyState::default()),
    }
}

pub fn update_dependency_policy_state<T>(
    store: &SqlStore,
    repository_identity: &str,
    mut update: impl FnMut(&mut DependencyPolicyState) -> Result<T>,
) -> Result<T> {
    let key = RecordKey::new().text(repository_identity);
    store.durable().update(|snapshot, writes| {
        let mut state = snapshot
            .get(&DEPENDENCY_POLICIES, &key)?
            .map_or_else(DependencyPolicyState::default, |record| record.value);
        let outcome = update(&mut state)?;
        validate(&state)?;
        writes.put(&DEPENDENCY_POLICIES, &key, &state)?;
        Ok(outcome)
    })
}
