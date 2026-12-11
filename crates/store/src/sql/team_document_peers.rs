use shared_errors::{Error, Result};

use crate::engine::{Engine, RecordKey, TEAM_DOCUMENT_PEERS, WriteSet};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const PEER_ENTROPY_FAILED: &str = "team document peer id generation failed";

fn key(repository: &str, document: &str) -> RecordKey {
    RecordKey::new().text(repository).text(document)
}

pub fn team_document_peer(engine: &Engine, repository: &str, document: &str) -> Result<u64> {
    let mut entropy = [0_u8; size_of::<u64>()];
    getrandom::fill(&mut entropy)
        .map_err(|error| Error::Validation { reason: format!("{PEER_ENTROPY_FAILED}: {error}") })?;
    let fresh = u64::from_le_bytes(entropy);
    let key = key(repository, document);
    engine.commit_optimistic(|snapshot| {
        if let Some(record) = snapshot.get(&TEAM_DOCUMENT_PEERS, &key)? {
            return Ok((WriteSet::new(), record.value));
        }
        let mut writes = WriteSet::new();
        writes.put(&TEAM_DOCUMENT_PEERS, &key, &fresh)?;
        Ok((writes, fresh))
    })
}

impl SqlStore {
    pub async fn team_document_peer(&self, repository: String, document: String) -> Result<u64> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository, &document))?, move || {
            team_document_peer(durable.handle()?.as_ref(), &repository, &document)
        })
        .await
    }
}
