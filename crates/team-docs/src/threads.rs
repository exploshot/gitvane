use loro::{LoroDoc, LoroValue, ValueOrContainer};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::OperationSpan;

use crate::document::{
    HeldOperations, ReplicaDocument, export_since, export_snapshot, export_updates, merge_verified,
    mutation_failed, new_doc, sorted_keys, verify_roots,
};
use crate::rejected;

const PROVIDER_THREADS: &str = "provider_threads";
const LOCAL_THREADS: &str = "local_threads";
const POSTED_LOCAL_THREADS: &str = "posted_local_threads";
const ANCHOR_SEPARATOR: &str = ":";
const AUTHOR_SEPARATOR: &str = ": ";
const BLOCK_SEPARATOR: &str = "\n\n";
const KEY_SEPARATOR: &str = ":";
const MAX_THREAD_PATH_BYTES: usize = 4096;
const MAX_THREAD_LINE: u64 = 10_000_000;
const MAX_THREAD_BODY_BYTES: usize = 65_536;
pub const MAX_PROVIDER_THREAD_BYTES: usize = 1_048_576;
const MAX_PROVIDER_THREAD_COMMENTS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadComment {
    pub external_id: Option<String>,
    pub author: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadOrigin {
    pub provider: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRecord {
    pub origin: Option<ThreadOrigin>,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub resolved: bool,
    pub comments: Vec<ThreadComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderThread {
    pub origin: ThreadOrigin,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub resolved: bool,
    pub comments: Vec<ThreadComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderMirror {
    pub mirrored_bytes: usize,
    pub skipped: Vec<ThreadOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostBackRequest {
    pub local_id: String,
    pub body: String,
}

pub struct ThreadDocument {
    doc: LoroDoc,
}

fn text(value: ValueOrContainer) -> Option<String> {
    match value.into_value() {
        Ok(LoroValue::String(text)) => Some(text.to_string()),
        _ => None,
    }
}

impl ReplicaDocument for ThreadDocument {
    fn merge_all(&self, updates: &[&[u8]]) -> Result<()> {
        merge_verified(&self.doc, updates, |incoming| {
            Self::verify(incoming)?;
            self.require_changed_provider_bounds(incoming)
        })
    }

    fn merge_stored(&self, bytes: &[u8]) -> Result<()> {
        ThreadDocument::merge_stored(self, bytes)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        ThreadDocument::snapshot(self)
    }

    fn updates_since(&self, logged: &[OperationSpan]) -> Result<Vec<Vec<u8>>> {
        export_since(&self.doc, logged)
    }

    fn held_operations(&self) -> HeldOperations {
        HeldOperations::in_document(&self.doc)
    }

    fn record_keys(&self) -> Vec<String> {
        [PROVIDER_THREADS, LOCAL_THREADS, POSTED_LOCAL_THREADS]
            .into_iter()
            .flat_map(|container| sorted_keys(&self.doc, container))
            .collect()
    }
}

impl ThreadDocument {
    pub fn new(peer: u64) -> Result<Self> {
        Ok(Self { doc: new_doc(peer)? })
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::new(peer)?;
        document.merge(snapshot)?;
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        export_snapshot(&self.doc)
    }

    pub fn all_updates(&self) -> Result<Vec<u8>> {
        export_updates(&self.doc)
    }

    pub fn merge(&self, bytes: &[u8]) -> Result<()> {
        self.merge_all(&[bytes])
    }

    pub fn merge_stored(&self, bytes: &[u8]) -> Result<()> {
        merge_verified(&self.doc, &[bytes], Self::verify)
    }

    fn require_changed_provider_bounds(&self, incoming: &LoroDoc) -> Result<()> {
        let LoroValue::Map(live) = self.doc.get_deep_value() else {
            return Err(rejected(TeamDocumentRejection::Decode));
        };
        let mut entries = Vec::new();
        incoming
            .get_map(PROVIDER_THREADS)
            .for_each(|key, value| entries.push((key.to_owned(), text(value))));
        for (key, encoded) in entries {
            let encoded = encoded.ok_or_else(|| rejected(TeamDocumentRejection::Decode))?;
            let unchanged = live.get(PROVIDER_THREADS).is_some_and(|value| {
                matches!(value, LoroValue::Map(threads)
                    if matches!(threads.get(&key), Some(LoroValue::String(value))
                        if value.as_str() == encoded))
            });
            if !unchanged {
                Self::require_provider_bounds(&encoded)?;
            }
        }
        Ok(())
    }

    fn verify(doc: &LoroDoc) -> Result<()> {
        verify_roots(doc, &[PROVIDER_THREADS, LOCAL_THREADS, POSTED_LOCAL_THREADS], false)?;
        Self::records(doc, PROVIDER_THREADS)?;
        for container in [LOCAL_THREADS, POSTED_LOCAL_THREADS] {
            for record in Self::records(doc, container)? {
                Self::require_local_bounds(&record)?;
            }
        }
        Ok(())
    }

    fn require_local_bounds(record: &ThreadRecord) -> Result<()> {
        let path = record
            .path
            .as_deref()
            .filter(|path| !path.is_empty())
            .ok_or_else(|| rejected(TeamDocumentRejection::EmptyThreadPath))?;
        let line = record
            .line
            .filter(|line| *line > 0)
            .ok_or_else(|| rejected(TeamDocumentRejection::ThreadLineZero))?;
        if path.len() > MAX_THREAD_PATH_BYTES || line > MAX_THREAD_LINE {
            return Err(rejected(TeamDocumentRejection::ThreadTooLarge));
        }
        for comment in &record.comments {
            if comment.body.is_empty() {
                return Err(rejected(TeamDocumentRejection::EmptyThreadBody));
            }
            if comment.body.len() > MAX_THREAD_BODY_BYTES {
                return Err(rejected(TeamDocumentRejection::ThreadTooLarge));
            }
        }
        Ok(())
    }

    fn require_provider_bounds(encoded: &str) -> Result<()> {
        if encoded.len() > MAX_PROVIDER_THREAD_BYTES {
            return Err(rejected(TeamDocumentRejection::ThreadTooLarge));
        }
        let record = Self::decode(encoded)?;
        if record.path.is_some_and(|path| path.len() > MAX_THREAD_PATH_BYTES)
            || record.line.is_some_and(|line| line > MAX_THREAD_LINE)
            || record.comments.len() > MAX_PROVIDER_THREAD_COMMENTS
        {
            return Err(rejected(TeamDocumentRejection::ThreadTooLarge));
        }
        Ok(())
    }

    pub fn mirror_provider(&self, threads: &[ProviderThread]) -> Result<ProviderMirror> {
        let mut mirror = ProviderMirror { mirrored_bytes: 0, skipped: Vec::new() };
        let mut records = Vec::with_capacity(threads.len());
        for thread in threads {
            Self::require_identifier(&thread.origin.provider)?;
            Self::require_identifier(&thread.origin.thread_id)?;
            let encoded = Self::encode(&ThreadRecord {
                origin: Some(thread.origin.clone()),
                path: thread.path.clone(),
                line: thread.line,
                resolved: thread.resolved,
                comments: thread.comments.clone(),
            })?;
            match Self::require_provider_bounds(&encoded) {
                Ok(()) => {
                    mirror.mirrored_bytes = mirror.mirrored_bytes.saturating_add(encoded.len());
                    records.push((Self::provider_key(&thread.origin), encoded));
                }
                Err(Error::TeamDocument { reason: TeamDocumentRejection::ThreadTooLarge }) => {
                    mirror.skipped.push(thread.origin.clone());
                }
                Err(error) => return Err(error),
            }
        }
        let map = self.doc.get_map(PROVIDER_THREADS);
        for key in sorted_keys(&self.doc, PROVIDER_THREADS)
            .iter()
            .filter(|key| !records.iter().any(|(kept, _)| kept == *key))
        {
            map.delete(key).map_err(mutation_failed)?;
        }
        for (key, encoded) in records {
            map.insert(&key, encoded).map_err(mutation_failed)?;
        }
        self.doc.commit();
        Ok(mirror)
    }

    pub fn without_provider_threads(&self, peer: u64) -> Result<Self> {
        let kept = Self::new(peer)?;
        for container in [LOCAL_THREADS, POSTED_LOCAL_THREADS] {
            let source = self.doc.get_map(container);
            let target = kept.doc.get_map(container);
            for key in sorted_keys(&self.doc, container) {
                let encoded = source
                    .get(&key)
                    .and_then(text)
                    .ok_or_else(|| rejected(TeamDocumentRejection::Decode))?;
                target.insert(&key, encoded).map_err(mutation_failed)?;
            }
        }
        kept.doc.commit();
        Ok(kept)
    }

    pub fn open_local(&self, local_id: &str, record: ThreadRecord) -> Result<()> {
        Self::require_identifier(local_id)?;
        if record.origin.is_some() {
            return Err(rejected(TeamDocumentRejection::invalid_identifier(local_id)));
        }
        Self::require_local_bounds(&record)?;
        self.doc
            .get_map(LOCAL_THREADS)
            .insert(local_id, Self::encode(&record)?)
            .map_err(mutation_failed)?;
        self.doc.commit();
        Ok(())
    }

    pub fn request_post_back(&self, local_id: &str) -> Result<PostBackRequest> {
        let record = self.require_local(local_id)?;
        if record.comments.is_empty() {
            return Err(rejected(TeamDocumentRejection::UnknownThread));
        }
        let anchor = record.path.as_ref().map(|path| match record.line {
            Some(line) => format!("{path}{ANCHOR_SEPARATOR}{line}"),
            None => path.clone(),
        });
        let body = anchor
            .into_iter()
            .chain(
                record
                    .comments
                    .iter()
                    .map(|comment| format!("{}{AUTHOR_SEPARATOR}{}", comment.author, comment.body)),
            )
            .collect::<Vec<_>>()
            .join(BLOCK_SEPARATOR);
        Ok(PostBackRequest { local_id: local_id.to_owned(), body })
    }

    pub fn record_posted(&self, local_id: &str, idempotency_key: &str) -> Result<()> {
        let record = self.require_local(local_id)?;
        Self::require_identifier(idempotency_key)?;
        self.doc
            .get_map(POSTED_LOCAL_THREADS)
            .insert(idempotency_key, Self::encode(&record)?)
            .map_err(mutation_failed)?;
        self.doc.get_map(LOCAL_THREADS).delete(local_id).map_err(mutation_failed)?;
        self.doc.commit();
        Ok(())
    }

    pub fn posted_local_threads(&self) -> Result<Vec<ThreadRecord>> {
        Self::records(&self.doc, POSTED_LOCAL_THREADS)
    }

    pub fn provider_threads(&self) -> Result<Vec<ThreadRecord>> {
        Self::records(&self.doc, PROVIDER_THREADS)
    }

    pub fn local_threads(&self) -> Result<Vec<ThreadRecord>> {
        Self::records(&self.doc, LOCAL_THREADS)
    }

    fn require_local(&self, local_id: &str) -> Result<ThreadRecord> {
        let value = self
            .doc
            .get_map(LOCAL_THREADS)
            .get(local_id)
            .ok_or_else(|| rejected(TeamDocumentRejection::UnknownThread))?;
        let encoded = text(value).ok_or_else(|| rejected(TeamDocumentRejection::Decode))?;
        Self::decode(&encoded)
    }

    fn records(doc: &LoroDoc, container: &str) -> Result<Vec<ThreadRecord>> {
        let mut entries = Vec::new();
        doc.get_map(container).for_each(|key, value| entries.push((key.to_owned(), text(value))));
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        entries
            .into_iter()
            .map(|(_, encoded)| {
                let encoded = encoded.ok_or_else(|| rejected(TeamDocumentRejection::Decode))?;
                Self::decode(&encoded)
            })
            .collect()
    }

    fn encode(record: &ThreadRecord) -> Result<String> {
        serde_json::to_string(record).map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    fn decode(encoded: &str) -> Result<ThreadRecord> {
        serde_json::from_str(encoded).map_err(|_| rejected(TeamDocumentRejection::Decode))
    }

    fn provider_key(origin: &ThreadOrigin) -> String {
        format!("{}{KEY_SEPARATOR}{}", origin.provider, origin.thread_id)
    }

    fn require_identifier(identifier: &str) -> Result<()> {
        if identifier.is_empty() {
            return Err(rejected(TeamDocumentRejection::invalid_identifier(identifier)));
        }
        Ok(())
    }
}
