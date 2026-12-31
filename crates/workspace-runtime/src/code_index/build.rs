use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use git_engine::{CodeIndexReader, IndexableFile, code_symbols};
use shared_errors::{CodeIndexSkip, Error, Result};
use store::{
    CodeChunk, CodeIndexNamespace, CodeIndexStore, CodeIndexView, CodePostings, CodeSegment,
    unreadable_code_index,
};
use team_docs::{SharedCodeBlob, SharedCodeChunk};

use crate::multiplan::now_ms;

use super::{
    CodeIndexReport, CodeIndexService, IndexedTree, REBUILDING, generated, namespace, poisoned,
    stored_files, text,
};

const BUILD_SLICE: Duration = Duration::from_secs(2);
const BATCH_MAX_BLOBS: usize = 4096;
const BATCH_MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const SMALL_SEGMENT_BLOBS: u32 = 128;
const SMALL_SEGMENT_BYTES: u64 = 1024 * 1024;
const MAX_SMALL_SEGMENTS: usize = 16;
const MAX_COUNT_PER_SOURCE_BYTE: usize = 8;
const COUNT_TOO_LARGE: &str = "code index batch exceeds supported units";

#[derive(Default)]
pub(super) struct Batch {
    pub(super) segment: CodeSegment,
    pub(super) postings: CodePostings,
    source_bytes: usize,
}

impl Batch {
    pub(super) fn is_full(&self) -> bool {
        self.segment.blobs.len() >= BATCH_MAX_BLOBS || self.source_bytes >= BATCH_MAX_SOURCE_BYTES
    }

    pub(super) fn add(&mut self, file: &IndexableFile, source: &str) -> Result<()> {
        let blob = count(self.segment.blobs.len())?;
        self.segment.blobs.push(file.blob_oid.clone());
        self.source_bytes += source.len();
        let symbols = match code_symbols(&file.path, source) {
            Err(Error::CodeIndexSkipped { .. }) => Vec::new(),
            outcome => outcome?,
        };
        for chunk in text::chunks(source, &symbols) {
            let ordinal = count(self.segment.chunks.len())?;
            self.segment.chunks.push(CodeChunk {
                blob,
                first_line: count(chunk.lines.start + 1)?,
                last_line: count(chunk.lines.end)?,
                terms: chunk.terms,
            });
            for (term, frequency) in chunk.frequencies {
                self.postings.entry(term).or_default().push((ordinal, frequency));
            }
        }
        Ok(())
    }

    pub(super) fn take(&mut self, shared: SharedCodeBlob, source: &str) -> Result<()> {
        if !fits(&shared, source) {
            return Ok(());
        }
        let blob = count(self.segment.blobs.len())?;
        let first = count(self.segment.chunks.len())?;
        self.segment.blobs.push(shared.oid);
        self.source_bytes += source.len();
        self.segment.chunks.extend(shared.chunks.into_iter().map(|chunk| CodeChunk {
            blob,
            first_line: chunk.first_line,
            last_line: chunk.last_line,
            terms: chunk.terms,
        }));
        for (term, entries) in shared.postings {
            self.postings.entry(term).or_default().extend(
                entries
                    .into_iter()
                    .map(|(chunk, frequency)| (chunk.saturating_add(first), frequency)),
            );
        }
        Ok(())
    }

    pub(super) fn into_shared(self, oid: String) -> SharedCodeBlob {
        SharedCodeBlob {
            oid,
            chunks: self
                .segment
                .chunks
                .into_iter()
                .map(|chunk| SharedCodeChunk {
                    first_line: chunk.first_line,
                    last_line: chunk.last_line,
                    terms: chunk.terms,
                })
                .collect(),
            postings: self.postings.into_iter().collect(),
        }
    }
}

fn fits(shared: &SharedCodeBlob, source: &str) -> bool {
    let lines = source.lines().count();
    let ceiling = source.len().saturating_mul(MAX_COUNT_PER_SOURCE_BYTE);
    let within = |value: u32| usize::try_from(value).is_ok_and(|value| value <= ceiling);
    let mut terms = HashSet::new();
    shared.chunks.len() <= lines.saturating_mul(2)
        && shared.postings.iter().map(|(_, entries)| entries.len()).sum::<usize>() <= ceiling
        && shared.chunks.iter().all(|chunk| {
            usize::try_from(chunk.last_line).is_ok_and(|last| last <= lines) && within(chunk.terms)
        })
        && shared.postings.iter().all(|(term, entries)| {
            terms.insert(term)
                && entries.iter().all(|(_, frequency)| *frequency > 0 && within(*frequency))
                && entries.is_sorted_by(|left, right| left.0 < right.0)
        })
}

struct Plan {
    files: Vec<IndexableFile>,
    retired: Vec<u64>,
    covered: HashSet<String>,
    room: bool,
}

pub(super) fn count(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| Error::Validation { reason: COUNT_TOO_LARGE.to_owned() })
}

impl CodeIndexService {
    pub(crate) fn build(
        &self,
        repo_path: &str,
        common_directory: &Path,
        checkpoint: &dyn Fn() -> Result<()>,
        progress: &dyn Fn(u32, Option<u32>) -> Result<()>,
    ) -> Result<CodeIndexReport> {
        let mut report = self.build_words(repo_path, common_directory, checkpoint, progress)?;
        if report.remaining == 0 {
            let vectors = self.add_meaning(repo_path, common_directory, checkpoint)?;
            report.indexed = report.indexed.saturating_add(vectors.added);
            report.remaining = vectors.pending;
        }
        Ok(report)
    }

    fn build_words(
        &self,
        repo_path: &str,
        common_directory: &Path,
        checkpoint: &dyn Fn() -> Result<()>,
        progress: &dyn Fn(u32, Option<u32>) -> Result<()>,
    ) -> Result<CodeIndexReport> {
        let store = self.store()?;
        let namespace = namespace(common_directory);
        let reader = CodeIndexReader::open(repo_path)?;
        let tree = reader.head_tree()?;
        let planned = match self.plan(store, &reader, namespace, tree.clone()) {
            Err(error) if unreadable_code_index(&error) => {
                tracing::warn!(%error, "{REBUILDING}");
                store.forget(namespace)?;
                self.plan(store, &reader, namespace, tree.clone())
            }
            planned => planned,
        }?;
        let Some(Plan { files, mut retired, mut covered, mut room }) = planned else {
            return Ok(CodeIndexReport::default());
        };
        let pending: Vec<&IndexableFile> =
            files.iter().filter(|file| !covered.contains(&file.blob_oid)).collect();
        let total = count(pending.len())?;
        let deadline = Instant::now() + BUILD_SLICE;
        let (mut visited, mut absent) = (0, 0);
        let mut report = CodeIndexReport::default();
        let mut batch = Batch::default();
        for file in &pending {
            if !room || Instant::now() >= deadline {
                break;
            }
            checkpoint()?;
            visited += 1;
            if reader.is_ignored(&file.path)? || !covered.insert(file.blob_oid.clone()) {
                continue;
            }
            match reader.text(&file.blob_oid) {
                Ok(source) if generated::is_generated_text(&source) => {
                    batch.segment.blobs.push(file.blob_oid.clone());
                    report.skipped += 1;
                }
                Ok(source) => {
                    batch.add(file, &source)?;
                    report.indexed += 1;
                }
                Err(Error::CodeIndexSkipped { reason: CodeIndexSkip::Absent }) => absent += 1,
                Err(Error::CodeIndexSkipped { .. }) => {
                    batch.segment.blobs.push(file.blob_oid.clone());
                    report.skipped += 1;
                }
                Err(error) => return Err(error),
            }
            progress(visited, Some(total))?;
            if batch.is_full() {
                let Batch { segment, postings, .. } = std::mem::take(&mut batch);
                room = store.append(namespace, &segment, postings, &retired, now_ms()?)?;
                retired.clear();
            }
        }
        if !batch.segment.blobs.is_empty() || !retired.is_empty() {
            let Batch { segment, postings, .. } = batch;
            room = store.append(namespace, &segment, postings, &retired, now_ms()?)?;
        }
        report.remaining = total - visited + absent;
        report.over_budget = !room && report.remaining > 0;
        if report.remaining == 0 {
            let version = store.view(namespace)?.version();
            let mut indexed = self.indexed.lock().map_err(|_| poisoned())?;
            indexed.retain(|known| known.namespace != namespace);
            indexed.push(IndexedTree { namespace, version, tree });
        }
        Ok(report)
    }

    fn plan(
        &self,
        store: &CodeIndexStore,
        reader: &CodeIndexReader,
        namespace: CodeIndexNamespace,
        tree: Option<String>,
    ) -> Result<Option<Plan>> {
        let view = compacted_view(store, namespace)?;
        let state = IndexedTree { namespace, version: view.version(), tree };
        if self.indexed.lock().map_err(|_| poisoned())?.contains(&state) {
            return Ok(None);
        }
        let files = stored_files(store, &view, reader, namespace, state.tree.as_deref())?;
        let (retired, covered) = survey(&view, &files)?;
        let room = view.has_room() || !retired.is_empty();
        Ok(Some(Plan { files, retired, covered, room }))
    }
}

fn compacted_view(store: &CodeIndexStore, namespace: CodeIndexNamespace) -> Result<CodeIndexView> {
    let view = store.view(namespace)?;
    let small: Vec<u64> = view
        .segments()
        .iter()
        .filter(|entry| entry.blobs < SMALL_SEGMENT_BLOBS && entry.bytes < SMALL_SEGMENT_BYTES)
        .map(|entry| entry.id)
        .collect();
    if small.len() <= MAX_SMALL_SEGMENTS {
        return Ok(view);
    }
    drop(view);
    store.merge(namespace, &small, now_ms()?)?;
    store.view(namespace)
}

pub(super) fn survey(
    view: &CodeIndexView,
    files: &[IndexableFile],
) -> Result<(Vec<u64>, HashSet<String>)> {
    let live: HashSet<&str> = files.iter().map(|file| file.blob_oid.as_str()).collect();
    let mut retired = Vec::new();
    let mut covered = HashSet::new();
    for entry in view.segments() {
        let blobs = view.segment(entry.id)?.blobs;
        let live_blobs = blobs.iter().filter(|blob| live.contains(blob.as_str())).count();
        if view.is_crowded() && live_blobs * 2 < blobs.len() {
            retired.push(entry.id);
        } else {
            covered.extend(blobs);
        }
    }
    Ok((retired, covered))
}
