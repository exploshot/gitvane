use loro::{ExportMode, LoroDoc, LoroValue, ValueOrContainer};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, TeamDocumentRejection};

use crate::document::{MAX_DOCUMENT_BYTES, ReplicaDocument, import_into};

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

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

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
    fn merge(&self, bytes: &[u8]) -> Result<()> {
        ThreadDocument::merge(self, bytes)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        ThreadDocument::snapshot(self)
    }

    fn record_count(&self) -> usize {
        [PROVIDER_THREADS, LOCAL_THREADS, POSTED_LOCAL_THREADS]
            .into_iter()
            .map(|container| self.doc.get_map(container).len())
            .sum()
    }
}

impl ThreadDocument {
    pub fn new(peer: u64) -> Result<Self> {
        let doc = LoroDoc::new();
        doc.set_peer_id(peer).map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        Ok(Self { doc })
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::new(peer)?;
        document.merge(snapshot)?;
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.doc.export(ExportMode::snapshot()).map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    pub fn all_updates(&self) -> Result<Vec<u8>> {
        self.doc
            .export(ExportMode::all_updates())
            .map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    pub fn merge(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let scratch = LoroDoc::new();
        import_into(&scratch, &self.snapshot()?)?;
        import_into(&scratch, bytes)?;
        Self::verify(&scratch)?;
        import_into(&self.doc, bytes)
    }

    fn verify(doc: &LoroDoc) -> Result<()> {
        Self::records(doc, PROVIDER_THREADS)?;
        for container in [LOCAL_THREADS, POSTED_LOCAL_THREADS] {
            for record in Self::records(doc, container)? {
                Self::require_local_bounds(&record)?;
            }
        }
        Ok(())
    }

    fn require_local_bounds(record: &ThreadRecord) -> Result<()> {
        if record.path.as_deref().is_some_and(str::is_empty) {
            return Err(rejected(TeamDocumentRejection::EmptyThreadPath));
        }
        if record.line == Some(0) {
            return Err(rejected(TeamDocumentRejection::ThreadLineZero));
        }
        let path_bytes = record.path.as_ref().map_or(0, String::len);
        if path_bytes > MAX_THREAD_PATH_BYTES
            || record.line.is_some_and(|line| line > MAX_THREAD_LINE)
        {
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

    pub fn mirror_provider(&self, threads: &[ProviderThread]) -> Result<()> {
        let map = self.doc.get_map(PROVIDER_THREADS);
        let mut current = Vec::new();
        map.for_each(|key, _| current.push(key.to_owned()));
        let kept: Vec<String> =
            threads.iter().map(|thread| Self::provider_key(&thread.origin)).collect();
        for key in current.iter().filter(|key| !kept.contains(key)) {
            map.delete(key).map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        }
        self.put_provider(threads)
    }

    fn put_provider(&self, threads: &[ProviderThread]) -> Result<()> {
        let map = self.doc.get_map(PROVIDER_THREADS);
        for thread in threads {
            Self::require_identifier(&thread.origin.provider)?;
            Self::require_identifier(&thread.origin.thread_id)?;
            let record = ThreadRecord {
                origin: Some(thread.origin.clone()),
                path: thread.path.clone(),
                line: thread.line,
                resolved: thread.resolved,
                comments: thread.comments.clone(),
            };
            map.insert(&Self::provider_key(&thread.origin), Self::encode(&record)?)
                .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        }
        self.doc.commit();
        Ok(())
    }

    pub fn open_local(&self, local_id: &str, record: ThreadRecord) -> Result<()> {
        Self::require_identifier(local_id)?;
        if record.origin.is_some() {
            return Err(rejected(TeamDocumentRejection::InvalidIdentifier));
        }
        Self::require_local_bounds(&record)?;
        self.doc
            .get_map(LOCAL_THREADS)
            .insert(local_id, Self::encode(&record)?)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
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
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        self.doc
            .get_map(LOCAL_THREADS)
            .delete(local_id)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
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
            return Err(rejected(TeamDocumentRejection::InvalidIdentifier));
        }
        Ok(())
    }
}
