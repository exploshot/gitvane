use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{DEPENDENCY_ECOSYSTEMS, Ecosystem};

use super::records::AdvisoryPointerRecord;
use super::{AdvisoryStore, INVALID_STATE, invalid, queries};
use crate::engine::{ADVISORY_POINTER, RecordKey, Snapshot, WriteSet};

const ABSENT: &str = "absent";
const POINTER_MISMATCH: &str = "published pointer does not match committed corpus provenance";
const POINTER_IDENTITY_DOMAIN: &[u8] = b"gitvane-advisory-pointer-v1";

impl AdvisoryStore {
    pub fn update_pointer(&mut self, now_millis: i64) -> Result<()> {
        let corpus_path = self.path.to_str().ok_or_else(|| invalid(INVALID_STATE))?.to_string();
        self.engine.commit_optimistic(|snapshot| {
            super::status::read_status(snapshot, self.budget_bytes, now_millis)?;
            let (revision, fetched_at) = corpus_identity(snapshot)?;
            let pointer =
                AdvisoryPointerRecord { corpus_path: corpus_path.clone(), revision, fetched_at };
            let mut writes = WriteSet::new();
            writes.put(&ADVISORY_POINTER, &RecordKey::new(), &pointer)?;
            Ok((writes, ()))
        })
    }
}

pub(super) fn corpus_identity(snapshot: &Snapshot) -> Result<(Option<String>, Option<i64>)> {
    corpus_identity_for_ecosystems(snapshot, &DEPENDENCY_ECOSYSTEMS)
}

pub(super) fn corpus_identity_for_ecosystems(
    snapshot: &Snapshot,
    ecosystems: &[Ecosystem],
) -> Result<(Option<String>, Option<i64>)> {
    let mut hasher = Sha256::new();
    hasher.update(POINTER_IDENTITY_DOMAIN);
    let mut revisions = Vec::new();
    for ecosystem in ecosystems {
        hasher.update(ecosystem.name().as_bytes());
        match queries::provenance(snapshot, *ecosystem)? {
            Some(row) => {
                super::records::revision(&row.revision)?;
                hasher.update(row.revision.as_bytes());
                revisions.push(row);
            }
            None => hasher.update(ABSENT.as_bytes()),
        }
    }
    let fetched = revisions.iter().map(|row| row.fetched_at).min();
    let revision = match revisions.as_slice() {
        [] => None,
        [only] => Some(only.revision.clone()),
        _ => Some(format!("{:x}", hasher.finalize())),
    };
    Ok((revision, fetched))
}

pub(super) fn validate_pointer(snapshot: &Snapshot, path: &Path) -> Result<()> {
    let row = snapshot
        .get(&ADVISORY_POINTER, &RecordKey::new())?
        .ok_or_else(|| invalid(POINTER_MISMATCH))?
        .value;
    let (revision, fetched_at) = corpus_identity(snapshot)?;
    if row.revision != revision
        || row.fetched_at != fetched_at
        || Path::new(&row.corpus_path) != path
    {
        return Err(invalid(POINTER_MISMATCH));
    }
    Ok(())
}
