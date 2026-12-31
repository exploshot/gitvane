use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use crate::cache_engine::{open_rebuildable_engine, rebuildable_directory};
use crate::code_embeddings::embedding_bytes;
use crate::engine::{
    CODE_EMBEDDING_MODELS, CODE_EMBEDDINGS, CODE_INDEX_FILES, CODE_INDEX_MANIFESTS,
    CODE_INDEX_POSTINGS, CODE_INDEX_SEGMENTS, CODE_INDEX_USES, Engine, RecordKey, RecordVersion,
    Snapshot, WriteSet, open_shared,
};
use crate::error::store_failure;

pub const CODE_INDEX_FILE_NAME: &str = "code-index.engine.redb";
pub const CODE_INDEX_REPOSITORY_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
pub const CODE_INDEX_BUDGET_BYTES: u64 = 1024 * 1024 * 1024;
const APPEND_HEADROOM_BYTES: u64 = 16 * 1024 * 1024;
const TERM_BUCKETS: u32 = 512;
const NAMESPACE_LAYOUT: u32 = 3;
const USE_RESOLUTION_MS: i64 = 60 * 60 * 1000;
const SUBJECT: &str = "code_index";
const MAX_STORED_TREE_FILES: usize = 100_000;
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
type PostingBuckets = BTreeMap<u32, StoredCodePostings>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSegmentEntry {
    pub id: u64,
    pub blobs: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeTreeFiles {
    pub tree: String,
    pub files: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCodeManifest {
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

    pub(crate) fn key(&self) -> RecordKey {
        RecordKey::new().fixed(&self.0)
    }

    fn segment_key(&self, segment: u64) -> RecordKey {
        self.key().u64(segment)
    }
}

pub struct CodeIndexStore {
    pub(crate) engine: Arc<Engine>,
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
        now_ms: i64,
    ) -> Result<bool> {
        let buckets = bucketed(postings);
        self.engine.commit_optimistic(|snapshot| {
            stage_segment(snapshot, namespace, segment, &buckets, retired, now_ms)
        })
    }

    pub fn merge(&self, namespace: CodeIndexNamespace, ids: &[u64], now_ms: i64) -> Result<bool> {
        self.engine.commit_optimistic(|snapshot| {
            let (_, manifest) = manifest(snapshot, namespace)?;
            if !ids.iter().all(|id| manifest.segments.iter().any(|entry| entry.id == *id)) {
                return Ok((WriteSet::new(), has_room(manifest.bytes())));
            }
            let (merged, postings) = merged_segments(snapshot, namespace, ids)?;
            stage_segment(snapshot, namespace, &merged, &bucketed(postings), ids, now_ms)
        })
    }

    pub fn forget(&self, namespace: CodeIndexNamespace) -> Result<()> {
        self.engine.commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            delete_repository(&mut writes, &namespace.key())?;
            Ok((writes, ()))
        })
    }

    pub fn record_tree_files(
        &self,
        namespace: CodeIndexNamespace,
        files: &CodeTreeFiles,
    ) -> Result<()> {
        let key = namespace.key();
        if files.files.len() > MAX_STORED_TREE_FILES {
            return Ok(());
        }
        self.engine.update(|snapshot, writes| {
            if snapshot.version(&CODE_INDEX_MANIFESTS, &key)? != RecordVersion::ABSENT {
                writes.put(&CODE_INDEX_FILES, &key, files)?;
            }
            Ok(())
        })
    }

    pub fn record_use(&self, namespace: CodeIndexNamespace, now_ms: i64) -> Result<()> {
        let key = namespace.key();
        self.engine.update(|snapshot, writes| {
            let recent = snapshot
                .get(&CODE_INDEX_USES, &key)?
                .is_some_and(|used| now_ms.saturating_sub(used.value) < USE_RESOLUTION_MS);
            if !recent && snapshot.version(&CODE_INDEX_MANIFESTS, &key)? != RecordVersion::ABSENT {
                writes.put(&CODE_INDEX_USES, &key, &now_ms)?;
            }
            Ok(())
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

    pub fn tree_files(&self, tree: &str) -> Result<Option<CodeTreeFiles>> {
        Ok(self
            .snapshot
            .get(&CODE_INDEX_FILES, &self.namespace.key())?
            .map(|record| record.value)
            .filter(|stored| stored.tree == tree))
    }

    pub fn segment(&self, id: u64) -> Result<CodeSegment> {
        stored_segment(&self.snapshot, self.namespace, id)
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

fn stored_segment(
    snapshot: &Snapshot,
    namespace: CodeIndexNamespace,
    id: u64,
) -> Result<CodeSegment> {
    snapshot
        .get(&CODE_INDEX_SEGMENTS, &namespace.segment_key(id))?
        .map(|record| record.value)
        .ok_or_else(|| store_failure("read", SUBJECT, SEGMENT_MISSING))
}

fn merged_segments(
    snapshot: &Snapshot,
    namespace: CodeIndexNamespace,
    ids: &[u64],
) -> Result<(CodeSegment, CodePostings)> {
    let mut merged = CodeSegment::default();
    let mut postings = CodePostings::new();
    for id in ids {
        let segment = stored_segment(snapshot, namespace, *id)?;
        let (blobs, chunks) = (ordinal(merged.blobs.len())?, ordinal(merged.chunks.len())?);
        merged.blobs.extend(segment.blobs);
        merged.chunks.extend(
            segment
                .chunks
                .into_iter()
                .map(|chunk| CodeChunk { blob: chunk.blob.saturating_add(blobs), ..chunk }),
        );
        let stored = snapshot.scan_prefix(&CODE_INDEX_POSTINGS, &namespace.segment_key(*id))?;
        for (term, entries) in stored.into_iter().flat_map(|(_, record)| record.value) {
            postings.entry(term).or_default().extend(
                entries
                    .into_iter()
                    .map(|(chunk, frequency)| (chunk.saturating_add(chunks), frequency)),
            );
        }
    }
    Ok((merged, postings))
}

fn stage_segment(
    snapshot: &Snapshot,
    namespace: CodeIndexNamespace,
    segment: &CodeSegment,
    buckets: &PostingBuckets,
    retired: &[u64],
    now_ms: i64,
) -> Result<(WriteSet, bool)> {
    let blobs = ordinal(segment.blobs.len())?;
    let (version, mut manifest) = manifest(snapshot, namespace)?;
    manifest.segments.retain(|entry| !retired.contains(&entry.id));
    let mut writes = WriteSet::new();
    for id in retired {
        delete_segments(&mut writes, &namespace.segment_key(*id))?;
    }
    if blobs > 0 {
        let id = snapshot.commit_counter()?.get() + 1;
        let key = namespace.segment_key(id);
        writes.put(&CODE_INDEX_SEGMENTS, &key, segment)?;
        for (bucket, stored) in buckets {
            writes.put(&CODE_INDEX_POSTINGS, &key.clone().u32(*bucket), stored)?;
        }
        let bytes = writes.staged_bytes();
        manifest.segments.push(CodeSegmentEntry { id, blobs, bytes });
    }
    let bytes = manifest.bytes();
    writes.put_if(&CODE_INDEX_MANIFESTS, &namespace.key(), version, &manifest)?;
    writes.put(&CODE_INDEX_USES, &namespace.key(), &now_ms)?;
    evict_unused_repositories(snapshot, &mut writes, namespace, bytes)?;
    Ok((writes, has_room(bytes)))
}

fn bucketed(postings: CodePostings) -> PostingBuckets {
    let mut buckets = PostingBuckets::new();
    for (term, entries) in postings {
        buckets.entry(bucket(&term)).or_default().push((term, entries));
    }
    buckets
}

fn ordinal(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|error| store_failure("append", SUBJECT, &error.to_string()))
}

pub fn unreadable_code_index(error: &Error) -> bool {
    matches!(error, Error::Store { .. } | Error::Migration { .. })
}

fn has_room(bytes: u64) -> bool {
    bytes.saturating_add(APPEND_HEADROOM_BYTES) <= CODE_INDEX_REPOSITORY_BUDGET_BYTES
}

fn bucket(term: &str) -> u32 {
    let digest = Sha256::digest(term.as_bytes());
    u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % TERM_BUCKETS
}

fn delete_repository(writes: &mut WriteSet, key: &RecordKey) -> Result<()> {
    writes.delete(&CODE_INDEX_MANIFESTS, key)?;
    writes.delete(&CODE_INDEX_FILES, key)?;
    writes.delete(&CODE_INDEX_USES, key)?;
    writes.delete(&CODE_EMBEDDING_MODELS, key)?;
    writes.delete_prefix(&CODE_EMBEDDINGS, key)?;
    delete_segments(writes, key)
}

fn delete_segments(writes: &mut WriteSet, prefix: &RecordKey) -> Result<()> {
    writes.delete_prefix(&CODE_INDEX_SEGMENTS, prefix)?;
    writes.delete_prefix(&CODE_INDEX_POSTINGS, prefix)
}

fn evict_unused_repositories(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    current: CodeIndexNamespace,
    current_bytes: u64,
) -> Result<()> {
    let current_key = current.key();
    let mut others = Vec::new();
    for key in snapshot.keys_in_prefix(&CODE_INDEX_MANIFESTS, &RecordKey::new())? {
        if key == current_key {
            continue;
        }
        let bytes = match snapshot.get(&CODE_INDEX_MANIFESTS, &key) {
            Err(error) if unreadable_code_index(&error) => {
                delete_repository(writes, &key)?;
                continue;
            }
            stored => stored?.map_or(0, |record| record.value.bytes()),
        };
        let bytes = bytes.saturating_add(embedding_bytes(snapshot, &key)?);
        others.push((snapshot.get(&CODE_INDEX_USES, &key)?.map(|used| used.value), key, bytes));
    }
    others.sort_by_key(|(used, _, _)| *used);
    let mut total =
        others.iter().map(|(_, _, bytes)| *bytes).fold(current_bytes, u64::saturating_add);
    for (_, key, bytes) in &others {
        if total <= CODE_INDEX_BUDGET_BYTES {
            break;
        }
        delete_repository(writes, key)?;
        total = total.saturating_sub(*bytes);
    }
    Ok(())
}
