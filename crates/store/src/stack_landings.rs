use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::engine::{RecordKey, RecordVersion, STACK_LANDINGS};

const KEY_WITHOUT_STACK: &str = "stack landing key names no stack";

fn landing_key(repository_identity: &str, stack_id: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(stack_id)
}

pub fn remember_stack_landing(
    store: &SqlStore,
    repository_identity: &str,
    stack_id: &str,
    landing: &str,
) -> Result<()> {
    let key = landing_key(repository_identity, stack_id);
    store.durable().put(&STACK_LANDINGS, &key, &landing.to_owned())
}

pub fn forget_stack_landing(
    store: &SqlStore,
    repository_identity: &str,
    stack_id: &str,
) -> Result<()> {
    let key = landing_key(repository_identity, stack_id);
    store.durable().delete_if_present(&STACK_LANDINGS, &key).map(drop)
}

pub fn stack_landing_remembered(
    store: &SqlStore,
    repository_identity: &str,
    stack_id: &str,
) -> Result<bool> {
    let key = landing_key(repository_identity, stack_id);
    let version = store.durable().snapshot()?.version(&STACK_LANDINGS, &key)?;
    Ok(version != RecordVersion::ABSENT)
}

pub fn remembered_stack_landings(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<Vec<(String, Result<String>)>> {
    let prefix = RecordKey::new().text(repository_identity);
    let records = store.durable().snapshot()?.scan_each(&STACK_LANDINGS, &prefix)?;
    records
        .into_iter()
        .map(|(key, record)| {
            let Some(stack_id) = key.texts()?.pop() else {
                return Err(Error::Validation { reason: KEY_WITHOUT_STACK.to_owned() });
            };
            Ok((stack_id, record.map(|record| record.value)))
        })
        .collect()
}
