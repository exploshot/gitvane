use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Result;

use crate::cache_engine::{open_rebuildable_engine, rebuildable_directory};
use crate::engine::{
    CODE_INDEX_MANIFESTS, CODE_INDEX_POSTINGS, CODE_INDEX_SEGMENTS, Engine, RecordKey,
    RecordVersion, Snapshot, WriteSet, open_shared,
};
use crate::error::store_failure;

pub const CODE_INDEX_FILE_NAME: &str = "code-index.engine.redb";
pub const CODE_INDEX_REPOSITORY_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
pub const CODE_INDEX_BUDGET_BYTES: u64 = 1024 * 1024 * 1024;
const APPEND_HEADROOM_BYTES: u64 = 16 * 1024 * 1024;
const TERM_BUCKETS: u32 = 512;
const NAMESPACE_LAYOUT: u32 = 1;
const SUBJECT: &str = "code_index";
const SEGMENT_MISSING: &str = "segment named by the manifest is missing";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeChunk {
    pub blob: u32,
    pub first_line: u32,
    pub last_line: u32,
    pub terms: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSegment {
    pub blobs: Vec<String>,
    pub chunks: Vec<CodeChunk>,
}

pub type CodePosting = (u32, u32);
pub type CodePostings = BTreeMap<String, Vec<CodePosting>>;
pub type StoredCodePostings = Vec<(String, Vec<CodePosting>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSegmentEntry {
    pub id: u64,
    pub blobs: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCodeManifest {
    pub(crate) indexed_at_ms: i64,
    pub(crate) segments: Vec<CodeSegmentEntry>,
}

impl StoredCodeManifest {
    fn bytes(&self) -> u64 {
        self.segments.iter().map(|segment| segment.bytes).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeIndexNamespace([u8; 32]);

impl CodeIndexNamespace {
    pub fn for_repository(common_directory: &OsStr) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(NAMESPACE_LAYOUT.to_be_bytes());
        hasher.update(common_directory.as_encoded_bytes());
        Self(hasher.finalize().into())
    }

    fn key(&self) -> RecordKey {
        RecordKey::new().fixed(&self.0)
    }

    fn segment_key(&self, segment: u64) -> RecordKey {
        self.key().u64(segment)
    }
}

pub struct CodeIndexStore {
    engine: Arc<Engine>,
}

impl CodeIndexStore {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        let path = rebuildable_directory(app_data_dir)?.join(CODE_INDEX_FILE_NAME);
        Ok(Self { engine: open_shared(&path, open_rebuildable_engine)? })
    }

    pub fn view(&self, namespace: CodeIndexNamespace) -> Result<CodeIndexView> {
        let snapshot = self.engine.snapshot()?;
        let (version, manifest) = manifest(&snapshot, namespace)?;
        Ok(CodeIndexView { snapshot, namespace, version, manifest })
    }

    pub fn append(
        &self,
        namespace: CodeIndexNamespace,
        segment: &CodeSegment,
        postings: CodePostings,
        retired: &[u64],
        indexed_at_ms: i64,
    ) -> Result<bool> {
        let blobs = u32::try_from(segment.blobs.len())
            .map_err(|error| store_failure("append", SUBJECT, &error.to_string()))?;
        let mut buckets: BTreeMap<u32, StoredCodePostings> = BTreeMap::new();
        for (term, entries) in postings {
            buckets.entry(bucket(&term)).or_default().push((term, entries));
        }
        self.engine.commit_optimistic(|snapshot| {
            let (version, mut manifest) = manifest(snapshot, namespace)?;
            manifest.segments.retain(|entry| !retired.contains(&entry.id));
            manifest.indexed_at_ms = indexed_at_ms;
            let mut writes = WriteSet::new();
            for id in retired {
                delete_segments(&mut writes, &namespace.segment_key(*id))?;
            }
            if blobs > 0 {
                let id = snapshot.commit_counter()?.get() + 1;
                let key = namespace.segment_key(id);
                writes.put(&CODE_INDEX_SEGMENTS, &key, segment)?;
                for (bucket, stored) in &buckets {
                    writes.put(&CODE_INDEX_POSTINGS, &key.clone().u32(*bucket), stored)?;
                }
                let bytes = writes.staged_bytes();
                manifest.segments.push(CodeSegmentEntry { id, blobs, bytes });
            }
            let bytes = manifest.bytes();
            writes.put_if(&CODE_INDEX_MANIFESTS, &namespace.key(), version, &manifest)?;
            evict_older_repositories(snapshot, &mut writes, namespace, bytes)?;
            Ok((writes, has_room(bytes)))
        })
    }
}

pub struct CodeIndexView {
    snapshot: Snapshot,
    namespace: CodeIndexNamespace,
    version: RecordVersion,
    manifest: StoredCodeManifest,
}

impl CodeIndexView {
    pub fn version(&self) -> RecordVersion {
        self.version
    }

    pub fn segments(&self) -> &[CodeSegmentEntry] {
        &self.manifest.segments
    }

    pub fn has_room(&self) -> bool {
        has_room(self.manifest.bytes())
    }

    pub fn is_crowded(&self) -> bool {
        self.manifest.bytes() > CODE_INDEX_REPOSITORY_BUDGET_BYTES / 2
    }

    pub fn segment(&self, id: u64) -> Result<CodeSegment> {
        self.snapshot
            .get(&CODE_INDEX_SEGMENTS, &self.namespace.segment_key(id))?
            .map(|record| record.value)
            .ok_or_else(|| store_failure("read", SUBJECT, SEGMENT_MISSING))
    }

    pub fn postings(&self, id: u64, term: &str) -> Result<Vec<CodePosting>> {
        let key = self.namespace.segment_key(id).u32(bucket(term));
        let stored = self.snapshot.get(&CODE_INDEX_POSTINGS, &key)?;
        Ok(stored
            .into_iter()
            .flat_map(|record| record.value)
            .find(|(stored_term, _)| stored_term == term)
            .map_or_else(Vec::new, |(_, entries)| entries))
    }
}

fn manifest(
    snapshot: &Snapshot,
    namespace: CodeIndexNamespace,
) -> Result<(RecordVersion, StoredCodeManifest)> {
    let stored = snapshot.get(&CODE_INDEX_MANIFESTS, &namespace.key())?;
    Ok(stored.map_or_else(
        || (RecordVersion::ABSENT, StoredCodeManifest::default()),
        |record| (record.version, record.value),
    ))
}

fn has_room(bytes: u64) -> bool {
    bytes.saturating_add(APPEND_HEADROOM_BYTES) <= CODE_INDEX_REPOSITORY_BUDGET_BYTES
}

fn bucket(term: &str) -> u32 {
    let digest = Sha256::digest(term.as_bytes());
    u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % TERM_BUCKETS
}

fn delete_segments(writes: &mut WriteSet, prefix: &RecordKey) -> Result<()> {
    writes.delete_prefix(&CODE_INDEX_SEGMENTS, prefix)?;
    writes.delete_prefix(&CODE_INDEX_POSTINGS, prefix)
}

fn evict_older_repositories(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    current: CodeIndexNamespace,
    current_bytes: u64,
) -> Result<()> {
    let current_key = current.key();
    let mut others = snapshot.scan_prefix(&CODE_INDEX_MANIFESTS, &RecordKey::new())?;
    others.retain(|(key, _)| *key != current_key);
    others.sort_by_key(|(_, record)| record.value.indexed_at_ms);
    let mut total = others
        .iter()
        .map(|(_, record)| record.value.bytes())
        .fold(current_bytes, u64::saturating_add);
    for (key, record) in &others {
        if total <= CODE_INDEX_BUDGET_BYTES {
            break;
        }
        writes.delete_if(&CODE_INDEX_MANIFESTS, key, record.version)?;
        delete_segments(writes, key)?;
        total = total.saturating_sub(record.value.bytes());
    }
    Ok(())
}
