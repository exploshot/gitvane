use shared_errors::{Error, Result};

use crate::engine::{
    Engine, RecordKey, TEAM_DOCUMENT_PEERS, TEAM_DOCUMENT_TRUSTED_PEERS, WriteSet,
};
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

fn trusted_key(node: &str) -> RecordKey {
    RecordKey::new().text(node)
}

pub fn trust_team_document_peer(engine: &Engine, node: &str) -> Result<()> {
    let key = trusted_key(node);
    engine.commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        writes.put(&TEAM_DOCUMENT_TRUSTED_PEERS, &key, &node.to_owned())?;
        Ok((writes, ()))
    })
}

pub fn list_trusted_team_document_peers(engine: &Engine) -> Result<Vec<String>> {
    let records =
        engine.snapshot()?.scan_prefix(&TEAM_DOCUMENT_TRUSTED_PEERS, &RecordKey::new())?;
    Ok(records.into_iter().map(|(_, record)| record.value).collect())
}

impl SqlStore {
    pub async fn trust_team_document_peer(&self, node: String) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&node)?, move || {
            trust_team_document_peer(durable.handle()?.as_ref(), &node)
        })
        .await
    }

    pub async fn list_trusted_team_document_peers(&self) -> Result<Vec<String>> {
        let durable = self.durable_handle();
        self.read(move || list_trusted_team_document_peers(durable.handle()?.as_ref())).await
    }

    pub async fn team_document_peer(&self, repository: String, document: String) -> Result<u64> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository, &document))?, move || {
            team_document_peer(durable.handle()?.as_ref(), &repository, &document)
        })
        .await
    }
}
