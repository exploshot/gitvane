// see NGG-3838
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::engine::{RecordKey, RecordVersion, TEAM_DOCUMENTS, WriteSet};

pub const MAX_TEAM_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

const EMPTY_FIELD: &str = "team document kind and id must be set";
const TOO_LARGE: &str = "team document snapshot exceeds the size limit";

fn document_key(kind: &str, document_id: &str) -> RecordKey {
    RecordKey::new().text(kind).text(document_id)
}

fn require_set(fields: &[&str]) -> Result<()> {
    if fields.iter().any(|field| field.is_empty()) {
        return Err(Error::Validation { reason: EMPTY_FIELD.to_owned() });
    }
    Ok(())
}

impl SqlStore {
    pub async fn merge_team_document(
        &self,
        kind: String,
        document_id: String,
        mut merge: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        require_set(&[&kind, &document_id])?;
        let key = document_key(&kind, &document_id);
        self.durable().commit_optimistic(|snapshot| {
            let stored = snapshot.get(&TEAM_DOCUMENTS, &key)?;
            if stored.as_ref().is_some_and(|record| record.value.len() > MAX_TEAM_DOCUMENT_BYTES) {
                return Err(Error::Validation { reason: TOO_LARGE.to_owned() });
            }
            let merged = merge(stored.as_ref().map(|record| record.value.as_slice()))?;
            if merged.len() > MAX_TEAM_DOCUMENT_BYTES {
                return Err(Error::Validation { reason: TOO_LARGE.to_owned() });
            }
            let version = stored.map_or(RecordVersion::ABSENT, |record| record.version);
            let mut writes = WriteSet::new();
            writes.put_if(&TEAM_DOCUMENTS, &key, version, &merged)?;
            Ok((writes, merged))
        })
    }

    pub async fn get_team_document(
        &self,
        kind: String,
        document_id: String,
    ) -> Result<Option<Vec<u8>>> {
        require_set(&[&kind, &document_id])?;
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            Ok(snapshot
                .get(&TEAM_DOCUMENTS, &document_key(&kind, &document_id))?
                .map(|record| record.value))
        })
        .await
    }

    pub async fn list_team_documents(&self, kind: String) -> Result<Vec<String>> {
        require_set(&[&kind])?;
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            snapshot
                .scan_prefix(&TEAM_DOCUMENTS, &RecordKey::new().text(&kind))?
                .iter()
                .map(|(key, _)| {
                    key.texts()?
                        .pop()
                        .ok_or_else(|| Error::Validation { reason: EMPTY_FIELD.to_owned() })
                })
                .collect()
        })
        .await
    }
}
