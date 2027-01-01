use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use engine_git::CodeIndexReader;
use shared_errors::{Error, Result};
use store::engine::RecordVersion;
use store::{
    CodeIndexNamespace, CodeIndexStore, CodeIndexView, CodeSegment, unreadable_code_index,
};

use super::meaning::Closest;
use super::{
    CodeIndexService, CodeSearchHit, CodeSearchReport, MAX_CODE_HIT_TEXT_BYTES, REBUILDING,
    namespace, poisoned, stored_files, text,
};
use crate::multiplan::now_ms;

const MAX_CACHED_VIEWS: usize = 4;
const MAX_QUERY_TERMS: usize = 16;
const CANDIDATES_PER_HIT: usize = 4;
const TERM_SATURATION: f64 = 1.2;
const LENGTH_WEIGHT: f64 = 0.75;
const RANK_OFFSET: f64 = 60.0;
const MEANING_UNAVAILABLE: &str = "search by meaning is unavailable, words only";
const INDEX_READ: &str = "read";
const INDEX_SUBJECT: &str = "code_index";
const POSTING_OUT_OF_RANGE: &str = "code index posting names an unknown chunk";

struct LiveSegment {
    id: u64,
    data: Arc<CodeSegment>,
    live: Vec<bool>,
}

pub(super) struct SearchView {
    namespace: CodeIndexNamespace,
    version: RecordVersion,
    tree: Option<String>,
    segments: Vec<LiveSegment>,
    paths: HashMap<String, String>,
    chunks: f64,
    average_terms: f64,
    complete: bool,
}

pub(super) struct Candidate {
    segment: usize,
    chunk: usize,
    score: f64,
}

pub(super) struct LiveChunk<'a> {
    pub(super) blob_oid: &'a str,
    pub(super) path: &'a str,
    pub(super) first_line: u32,
    pub(super) last_line: u32,
    segment: usize,
    chunk: usize,
}

impl LiveChunk<'_> {
    pub(super) fn scored(&self, score: f64) -> Candidate {
        Candidate { segment: self.segment, chunk: self.chunk, score }
    }
}

impl CodeIndexService {
    pub(crate) fn search(
        &self,
        repo_path: &str,
        common_directory: &Path,
        query: &str,
        limit: u32,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<CodeSearchReport> {
        let namespace = namespace(common_directory);
        let store = self.store()?;
        let reader = CodeIndexReader::open(repo_path)?;
        let asked = (repo_path, query, limit);
        match self.search_stored(store, &reader, namespace, asked, checkpoint) {
            Err(error) if unreadable_code_index(&error) => {
                tracing::warn!(%error, "{REBUILDING}");
                store.forget(namespace)?;
                Ok(CodeSearchReport::default())
            }
            found => found,
        }
    }

    fn search_stored(
        &self,
        store: &CodeIndexStore,
        reader: &CodeIndexReader,
        namespace: CodeIndexNamespace,
        (repo_path, query, limit): (&str, &str, u32),
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<CodeSearchReport> {
        let index = store.view(namespace)?;
        let view = self.search_view(store, reader, &index, namespace)?;
        store.record_use(namespace, now_ms()?)?;
        checkpoint()?;
        let mut candidates = ranked(&view, &index, query, checkpoint)?;
        let mut report = CodeSearchReport { complete: view.complete, ..Default::default() };
        let limit = limit as usize;
        let kept = candidates.len().min(limit.saturating_mul(CANDIDATES_PER_HIT));
        report.truncated = candidates.len() > kept;
        if report.truncated {
            candidates.select_nth_unstable_by(kept, by_score);
            candidates.truncate(kept);
        }
        candidates.sort_unstable_by(by_score);
        let wanted = limit.saturating_mul(CANDIDATES_PER_HIT);
        match self.closest(repo_path, store, &view, query, wanted) {
            Ok(Closest::Ranked(closest)) => candidates = fused(candidates, closest),
            Ok(Closest::Off) => {}
            Ok(Closest::WordsOnly) => report.words_only = true,
            Err(error) => {
                tracing::warn!(%error, "{MEANING_UNAVAILABLE}");
                report.words_only = true;
            }
        }
        for candidate in &candidates {
            if report.hits.len() == limit {
                report.truncated = true;
                break;
            }
            checkpoint()?;
            if let Some(hit) = resolve(reader, &view, candidate)? {
                report.hits.push(hit);
            }
        }
        Ok(report)
    }

    pub(super) fn search_view(
        &self,
        store: &CodeIndexStore,
        reader: &CodeIndexReader,
        index: &CodeIndexView,
        namespace: CodeIndexNamespace,
    ) -> Result<Arc<SearchView>> {
        let tree = reader.head_tree()?;
        let previous: Vec<Arc<SearchView>> = self
            .views
            .lock()
            .map_err(|_| poisoned())?
            .iter()
            .filter(|view| view.namespace == namespace)
            .map(Arc::clone)
            .collect();
        if let Some(current) =
            previous.iter().find(|view| view.version == index.version() && view.tree == tree)
        {
            return Ok(Arc::clone(current));
        }
        let view = Arc::new(SearchView::load(store, reader, index, namespace, tree, &previous)?);
        let mut views = self.views.lock().map_err(|_| poisoned())?;
        views.retain(|cached| {
            cached.namespace != namespace
                || (cached.version == view.version && cached.tree != view.tree)
        });
        while views.len() >= MAX_CACHED_VIEWS {
            views.remove(0);
        }
        views.push(Arc::clone(&view));
        Ok(view)
    }
}

impl SearchView {
    pub(super) fn namespace(&self) -> CodeIndexNamespace {
        self.namespace
    }

    pub(super) fn live_chunks(&self) -> impl Iterator<Item = LiveChunk<'_>> {
        self.segments.iter().enumerate().flat_map(move |(segment, held)| {
            held.data.chunks.iter().zip(&held.live).enumerate().filter_map(
                move |(chunk, (stored, live))| {
                    let blob_oid = held.data.blobs.get(stored.blob as usize)?;
                    let path = self.paths.get(blob_oid)?;
                    live.then_some(LiveChunk {
                        blob_oid,
                        path,
                        first_line: stored.first_line,
                        last_line: stored.last_line,
                        segment,
                        chunk,
                    })
                },
            )
        })
    }

    fn load(
        store: &CodeIndexStore,
        reader: &CodeIndexReader,
        index: &CodeIndexView,
        namespace: CodeIndexNamespace,
        tree: Option<String>,
        previous: &[Arc<SearchView>],
    ) -> Result<Self> {
        let files = stored_files(store, index, reader, namespace, tree.as_deref())?;
        let known: HashMap<u64, &Arc<CodeSegment>> = previous
            .iter()
            .flat_map(|view| &view.segments)
            .map(|segment| (segment.id, &segment.data))
            .collect();
        let live: HashSet<&str> = files.iter().map(|file| file.blob_oid.as_str()).collect();
        let mut covered = HashSet::new();
        let mut segments = Vec::with_capacity(index.segments().len());
        let (mut chunks, mut terms) = (0.0, 0.0);
        for entry in index.segments() {
            let data = match known.get(&entry.id) {
                Some(data) => Arc::clone(data),
                None => Arc::new(index.segment(entry.id)?),
            };
            let live_blobs: Vec<bool> = data
                .blobs
                .iter()
                .map(|blob| live.contains(blob.as_str()) && covered.insert(blob.clone()))
                .collect();
            let live: Vec<bool> = data
                .chunks
                .iter()
                .map(|chunk| live_blobs.get(chunk.blob as usize).copied() == Some(true))
                .collect();
            for (chunk, _) in data.chunks.iter().zip(&live).filter(|(_, live)| **live) {
                chunks += 1.0;
                terms += f64::from(chunk.terms);
            }
            segments.push(LiveSegment { id: entry.id, data, live });
        }
        let mut complete = true;
        for file in files.iter().filter(|file| !covered.contains(&file.blob_oid)) {
            if !reader.is_ignored(&file.path)? {
                complete = false;
                break;
            }
        }
        let mut paths: HashMap<String, String> = HashMap::with_capacity(files.len());
        for file in files {
            if let Some(known) = paths.get(&file.blob_oid)
                && !reader.is_ignored(known)?
            {
                continue;
            }
            paths.insert(file.blob_oid, file.path);
        }
        let average_terms = if chunks > 0.0 { terms / chunks } else { 1.0 };
        Ok(Self {
            namespace,
            version: index.version(),
            tree,
            segments,
            paths,
            chunks,
            average_terms,
            complete,
        })
    }
}

fn ranked(
    view: &SearchView,
    index: &CodeIndexView,
    query: &str,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Vec<Candidate>> {
    let mut scores: Vec<Vec<f64>> =
        view.segments.iter().map(|segment| vec![0.0; segment.live.len()]).collect();
    let mut terms = Vec::new();
    for term in text::terms_of(query) {
        if terms.len() < MAX_QUERY_TERMS && !terms.contains(&term) {
            terms.push(term);
        }
    }
    for term in &terms {
        checkpoint()?;
        let mut found = Vec::with_capacity(view.segments.len());
        let mut matching = 0.0;
        for segment in &view.segments {
            let mut postings = index.postings(segment.id, term)?;
            postings.retain(|(chunk, _)| segment.live.get(*chunk as usize) == Some(&true));
            matching += postings.iter().map(|_| 1.0).sum::<f64>();
            found.push(postings);
        }
        let rarity = (1.0 + (view.chunks - matching + 0.5) / (matching + 0.5)).ln();
        for ((segment, postings), scores) in view.segments.iter().zip(found).zip(&mut scores) {
            for (ordinal, frequency) in postings {
                let ordinal = ordinal as usize;
                let (Some(chunk), Some(score)) =
                    (segment.data.chunks.get(ordinal), scores.get_mut(ordinal))
                else {
                    return Err(corrupt());
                };
                let length = f64::from(chunk.terms) / view.average_terms;
                let frequency = f64::from(frequency);
                *score += rarity * frequency * (TERM_SATURATION + 1.0)
                    / (frequency
                        + TERM_SATURATION * (1.0 - LENGTH_WEIGHT + LENGTH_WEIGHT * length));
            }
        }
    }
    Ok(scores
        .iter()
        .enumerate()
        .flat_map(|(segment, scores)| {
            scores
                .iter()
                .enumerate()
                .filter(|(_, score)| **score > 0.0)
                .map(move |(chunk, score)| Candidate { segment, chunk, score: *score })
        })
        .collect())
}

fn fused(words: Vec<Candidate>, meaning: Vec<Candidate>) -> Vec<Candidate> {
    let mut merged: HashMap<(usize, usize), f64> = HashMap::new();
    for ranking in [words, meaning] {
        for (rank, candidate) in (0_u32..).zip(ranking) {
            *merged.entry((candidate.segment, candidate.chunk)).or_default() +=
                1.0 / (RANK_OFFSET + f64::from(rank));
        }
    }
    let mut candidates: Vec<Candidate> = merged
        .into_iter()
        .map(|((segment, chunk), score)| Candidate { segment, chunk, score })
        .collect();
    candidates.sort_unstable_by(by_score);
    candidates
}

pub(super) fn by_score(left: &Candidate, right: &Candidate) -> std::cmp::Ordering {
    right
        .score
        .total_cmp(&left.score)
        .then_with(|| (left.segment, left.chunk).cmp(&(right.segment, right.chunk)))
}

fn resolve(
    reader: &CodeIndexReader,
    view: &SearchView,
    candidate: &Candidate,
) -> Result<Option<CodeSearchHit>> {
    let data = &view.segments.get(candidate.segment).ok_or_else(corrupt)?.data;
    let chunk = data.chunks.get(candidate.chunk).ok_or_else(corrupt)?;
    let blob_oid = data.blobs.get(chunk.blob as usize).ok_or_else(corrupt)?;
    let path = view.paths.get(blob_oid).ok_or_else(corrupt)?;
    if reader.is_ignored(path)? {
        return Ok(None);
    }
    let source = reader.text(blob_oid)?;
    let first = chunk.first_line.checked_sub(1).ok_or_else(corrupt)? as usize;
    let lines: Vec<&str> = source.lines().take(chunk.last_line as usize).skip(first).collect();
    let mut text = lines.join("\n");
    let text_truncated = text.len() > MAX_CODE_HIT_TEXT_BYTES;
    if text_truncated {
        text.truncate(text.floor_char_boundary(MAX_CODE_HIT_TEXT_BYTES));
    }
    Ok(Some(CodeSearchHit {
        blob_oid: blob_oid.clone(),
        path: path.clone(),
        first_line: chunk.first_line,
        last_line: chunk.last_line,
        score: candidate.score,
        text,
        text_truncated,
    }))
}

fn corrupt() -> Error {
    Error::Store {
        operation: INDEX_READ,
        table: INDEX_SUBJECT.to_owned(),
        detail: POSTING_OUT_OF_RANGE.to_owned(),
    }
}
