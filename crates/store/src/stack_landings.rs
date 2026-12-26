use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{RecordKey, STACK_LANDINGS};

fn landing_key(repository_identity: &str, stack_id: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(stack_id)
}

pub fn remember_stack_landing(
    store: &SqlStore,
    repository_identity: &str,
    stack_id: &str,
    landing: &str,
) -> Result<()> {
    let record = (stack_id.to_owned(), landing.to_owned());
    store.durable().put(&STACK_LANDINGS, &landing_key(repository_identity, stack_id), &record)
}

pub fn forget_stack_landing(
    store: &SqlStore,
    repository_identity: &str,
    stack_id: &str,
) -> Result<()> {
    let key = landing_key(repository_identity, stack_id);
    store.durable().delete_if_present(&STACK_LANDINGS, &key).map(drop)
}

pub fn remembered_stack_landings(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<Vec<(String, String)>> {
    let prefix = RecordKey::new().text(repository_identity);
    let records = store.durable().snapshot()?.scan_prefix(&STACK_LANDINGS, &prefix)?;
    Ok(records.into_iter().map(|(_, record)| record.value).collect())
}
