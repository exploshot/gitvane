use std::collections::{HashMap, HashSet};
use std::path::Path;

use engine_git::CodeIndexReader;
use shared_errors::{Error, Result};
use store::{CODE_EMBEDDING_MODEL_BUDGET_BYTES, CodeEmbedding, CodeIndexStore, EmbeddingModel};

use super::search::{Candidate, LiveChunk, SearchView, by_score};
use super::{CodeIndexService, holds_config_secret, is_secret_path, namespace, secret_lines};
use crate::multiplan::now_ms;

const VECTORS_PER_SLICE: usize = 128;
const TEXTS_PER_REQUEST: usize = 16;
const MAX_EMBEDDED_BYTES: usize = 8 * 1024;
const BYTES_PER_DIMENSION: u64 = 2;
const ROW_OVERHEAD_BYTES: u64 = 80;
const TOO_MANY_VECTORS: &str = "code vector count exceeds supported units";
const UNREADABLE_QUERY_VECTOR: &str = "the service returned no vector for the query";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeaningAccess {
    Off,
    Withheld,
    Allowed(EmbeddingModel),
}

pub trait CodeMeaning: Send + Sync {
    fn access(&self, repo_path: &str) -> Result<MeaningAccess>;

    fn vectors(&self, model: &EmbeddingModel, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

pub(super) enum Closest {
    Off,
    WordsOnly,
    Ranked(Vec<Candidate>),
}

#[derive(Default)]
pub(super) struct Vectors {
    pub(super) added: u32,
    pub(super) pending: u32,
}

impl CodeIndexService {
    pub(super) fn add_meaning(
        &self,
        repo_path: &str,
        common_directory: &Path,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<Vectors> {
        let Some(meaning) = &self.meaning else { return Ok(Vectors::default()) };
        let MeaningAccess::Allowed(model) = meaning.access(repo_path)? else {
            return Ok(Vectors::default());
        };
        let access = MeaningAccess::Allowed(model.clone());
        let store = self.store()?;
        let namespace = namespace(common_directory);
        let reader = CodeIndexReader::open(repo_path)?;
        let index = store.view(namespace)?;
        let view = self.search_view(store, &reader, &index, namespace)?;
        let held: HashSet<(String, u32)> = store
            .model_embeddings(namespace, &model)?
            .into_iter()
            .map(|embedding| (embedding.blob_oid, embedding.chunk))
            .collect();
        let row = u64::from(model.dimensions) * BYTES_PER_DIMENSION + ROW_OVERHEAD_BYTES;
        let rows =
            usize::try_from(CODE_EMBEDDING_MODEL_BUDGET_BYTES / row / 2).map_err(|_| too_many())?;
        let capacity = rows.saturating_sub(held.len());
        let missing: Vec<LiveChunk<'_>> = view
            .live_chunks()
            .filter(|chunk| !held.contains(&(chunk.blob_oid.to_owned(), chunk.first_line)))
            .take(capacity)
            .collect();
        let mut added = 0;
        let mut visited = 0;
        for batch in missing.chunks(TEXTS_PER_REQUEST) {
            if visited >= VECTORS_PER_SLICE || meaning.access(repo_path)? != access {
                break;
            }
            checkpoint()?;
            visited += batch.len();
            let mut chunks = Vec::with_capacity(batch.len());
            let mut texts = Vec::with_capacity(batch.len());
            for chunk in batch {
                if let Some(text) = sendable_text(&reader, chunk)? {
                    chunks.push(chunk);
                    texts.push(text);
                }
            }
            if texts.is_empty() {
                continue;
            }
            let vectors = meaning.vectors(&model, &texts)?;
            let rows: Vec<CodeEmbedding> = chunks
                .iter()
                .zip(vectors)
                .map(|(chunk, vector)| CodeEmbedding {
                    model: model.clone(),
                    blob_oid: chunk.blob_oid.to_owned(),
                    chunk: chunk.first_line,
                    vector,
                })
                .collect();
            store.put_embeddings(namespace, &model, &rows, now_ms()?)?;
            added += rows.len();
        }
        let pending = if added > 0 { missing.len().saturating_sub(visited) } else { 0 };
        Ok(Vectors {
            added: u32::try_from(added).map_err(|_| too_many())?,
            pending: u32::try_from(pending).map_err(|_| too_many())?,
        })
    }

    pub(super) fn closest(
        &self,
        repo_path: &str,
        store: &CodeIndexStore,
        view: &SearchView,
        query: &str,
        limit: usize,
    ) -> Result<Closest> {
        let Some(meaning) = &self.meaning else { return Ok(Closest::Off) };
        let model = match meaning.access(repo_path)? {
            MeaningAccess::Off => return Ok(Closest::Off),
            MeaningAccess::Withheld => return Ok(Closest::WordsOnly),
            MeaningAccess::Allowed(model) => model,
        };
        let held: HashMap<(String, u32), CodeEmbedding> = store
            .model_embeddings(view.namespace(), &model)?
            .into_iter()
            .map(|embedding| ((embedding.blob_oid.clone(), embedding.chunk), embedding))
            .collect();
        if held.is_empty() {
            return Ok(Closest::WordsOnly);
        }
        let vectors = meaning.vectors(&model, &[query.to_owned()])?;
        let Some(wanted) = vectors.first() else {
            return Err(Error::Validation { reason: UNREADABLE_QUERY_VECTOR.to_owned() });
        };
        let mut closest = Vec::new();
        for chunk in view.live_chunks() {
            if let Some(embedding) = held.get(&(chunk.blob_oid.to_owned(), chunk.first_line)) {
                let score = f64::from(embedding.similarity(&model, wanted)?);
                closest.push(chunk.scored(score));
            }
        }
        closest.sort_unstable_by(by_score);
        closest.truncate(limit);
        Ok(Closest::Ranked(closest))
    }
}

fn too_many() -> Error {
    Error::Validation { reason: TOO_MANY_VECTORS.to_owned() }
}

fn sendable_text(reader: &CodeIndexReader, chunk: &LiveChunk<'_>) -> Result<Option<String>> {
    if is_secret_path(chunk.path) || reader.is_ignored(chunk.path)? {
        return Ok(None);
    }
    let source = reader.text(chunk.blob_oid)?;
    let all: Vec<&str> = source.lines().collect();
    if holds_config_secret(chunk.path, &all) {
        return Ok(None);
    }
    let secret = secret_lines(&all);
    let first = (chunk.first_line as usize).saturating_sub(1);
    let last = (chunk.last_line as usize).min(all.len());
    let (Some(lines), Some(flags)) = (all.get(first..last), secret.get(first..last)) else {
        return Ok(None);
    };
    if flags.contains(&true) {
        return Ok(None);
    }
    let mut text = lines.join("\n");
    text.truncate(text.floor_char_boundary(MAX_EMBEDDED_BYTES));
    Ok((!text.trim().is_empty()).then_some(text))
}
