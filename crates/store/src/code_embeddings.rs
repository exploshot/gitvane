use std::cmp::Reverse;
use std::collections::BTreeMap;

use half::f16;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use crate::code_index::{CodeIndexNamespace, CodeIndexStore};
use crate::engine::{
    CODE_EMBEDDING_MODELS, CODE_EMBEDDINGS, CODE_INDEX_MANIFESTS, RecordKey, RecordVersion,
    Snapshot, WriteSet,
};

pub const CODE_EMBEDDING_MODEL_BUDGET_BYTES: u64 = 64 * 1024 * 1024;
pub const CODE_EMBEDDING_RESIDENT_MODELS: usize = 2;
const SHARDS: u32 = 256;
const ROW_OVERHEAD_BYTES: u64 = 80;
const INVALID_VECTOR: &str = "code embedding vector does not fit its model";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingModel {
    pub id: String,
    pub revision: String,
    pub dimensions: u32,
    pub quantisation: String,
    pub chunker: u32,
}

impl EmbeddingModel {
    fn digest(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for text in [&self.id, &self.revision, &self.quantisation] {
            hasher.update(text.len().to_be_bytes());
            hasher.update(text.as_bytes());
        }
        hasher.update(self.dimensions.to_be_bytes());
        hasher.update(self.chunker.to_be_bytes());
        hasher.finalize().into()
    }

    fn require_fit(&self, vector: &[f32]) -> Result<()> {
        let fits = u32::try_from(vector.len()).is_ok_and(|length| length == self.dimensions)
            && vector.iter().all(|value| value.is_finite());
        if !fits {
            return Err(Error::Validation { reason: INVALID_VECTOR.to_owned() });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodeEmbedding {
    pub model: EmbeddingModel,
    pub blob_oid: String,
    pub chunk: u32,
    pub vector: Vec<f32>,
}

impl CodeEmbedding {
    pub fn similarity(&self, model: &EmbeddingModel, query: &[f32]) -> Result<f32> {
        if self.model != *model {
            return Err(Error::CodeEmbeddingMismatch);
        }
        model.require_fit(query)?;
        let dot: f32 = self.vector.iter().zip(query).map(|(left, right)| left * right).sum();
        let norm = |vector: &[f32]| vector.iter().map(|value| value * value).sum::<f32>().sqrt();
        let scale = norm(&self.vector) * norm(query);
        Ok(if scale > 0.0 { dot / scale } else { 0.0 })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct StoredEmbeddingShardUse {
    bytes: u64,
    used_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredEmbeddingModel {
    model: EmbeddingModel,
    used_ms: i64,
    shards: BTreeMap<u32, StoredEmbeddingShardUse>,
}

impl StoredEmbeddingModel {
    fn bytes(&self) -> u64 {
        self.shards.values().map(|shard| shard.bytes).sum()
    }
}

pub type StoredEmbeddingShard = BTreeMap<(String, u32), Vec<u8>>;

impl CodeIndexStore {
    pub fn put_embeddings(
        &self,
        namespace: CodeIndexNamespace,
        model: &EmbeddingModel,
        embeddings: &[CodeEmbedding],
        now_ms: i64,
    ) -> Result<()> {
        let mut shards: BTreeMap<u32, StoredEmbeddingShard> = BTreeMap::new();
        for embedding in embeddings {
            if embedding.model != *model {
                return Err(Error::CodeEmbeddingMismatch);
            }
            model.require_fit(&embedding.vector)?;
            let stored = embedding
                .vector
                .iter()
                .flat_map(|value| f16::from_f32(*value).to_le_bytes())
                .collect();
            shards
                .entry(shard_of(&embedding.blob_oid))
                .or_default()
                .insert((embedding.blob_oid.clone(), embedding.chunk), stored);
        }
        self.engine.commit_optimistic(|snapshot| {
            stage_embeddings(snapshot, namespace, model, &shards, now_ms)
        })
    }

    pub fn model_embeddings(
        &self,
        namespace: CodeIndexNamespace,
        model: &EmbeddingModel,
    ) -> Result<Vec<CodeEmbedding>> {
        let stored =
            self.engine.snapshot()?.scan_prefix(&CODE_EMBEDDINGS, &model_key(namespace, model))?;
        Ok(stored.into_iter().flat_map(|(_, record)| decoded(model, record.value)).collect())
    }

    pub fn embeddings(
        &self,
        namespace: CodeIndexNamespace,
        model: &EmbeddingModel,
        blob_oid: &str,
    ) -> Result<Vec<CodeEmbedding>> {
        let key = shard_key(namespace, model, shard_of(blob_oid));
        let Some(stored) = self.engine.snapshot()?.get(&CODE_EMBEDDINGS, &key)? else {
            return Ok(Vec::new());
        };
        let mut found = decoded(model, stored.value);
        found.retain(|embedding| embedding.blob_oid == blob_oid);
        Ok(found)
    }
}

fn decoded(model: &EmbeddingModel, shard: StoredEmbeddingShard) -> Vec<CodeEmbedding> {
    shard
        .into_iter()
        .map(|((blob_oid, chunk), bytes)| CodeEmbedding {
            model: model.clone(),
            blob_oid,
            chunk,
            vector: bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| f16::from_le_bytes(*pair).to_f32())
                .collect(),
        })
        .collect()
}

pub(crate) fn embedding_bytes(snapshot: &Snapshot, repository: &RecordKey) -> Result<u64> {
    let stored = snapshot.get(&CODE_EMBEDDING_MODELS, repository)?;
    Ok(stored.map_or(0, |record| record.value.iter().map(StoredEmbeddingModel::bytes).sum()))
}

fn shard_of(blob_oid: &str) -> u32 {
    let digest = Sha256::digest(blob_oid.as_bytes());
    u32::from(digest[0]) % SHARDS
}

fn model_key(namespace: CodeIndexNamespace, model: &EmbeddingModel) -> RecordKey {
    namespace.key().fixed(&model.digest())
}

fn shard_key(namespace: CodeIndexNamespace, model: &EmbeddingModel, shard: u32) -> RecordKey {
    model_key(namespace, model).u32(shard)
}

fn stage_embeddings(
    snapshot: &Snapshot,
    namespace: CodeIndexNamespace,
    model: &EmbeddingModel,
    added: &BTreeMap<u32, StoredEmbeddingShard>,
    now_ms: i64,
) -> Result<(WriteSet, ())> {
    let mut writes = WriteSet::new();
    let key = namespace.key();
    if snapshot.version(&CODE_INDEX_MANIFESTS, &key)? == RecordVersion::ABSENT {
        return Ok((writes, ()));
    }
    let (version, mut models) = snapshot.get(&CODE_EMBEDDING_MODELS, &key)?.map_or_else(
        || (RecordVersion::ABSENT, Vec::new()),
        |record| (record.version, record.value),
    );
    let mut current = match models.iter().position(|held| held.model == *model) {
        Some(index) => models.remove(index),
        None => {
            StoredEmbeddingModel { model: model.clone(), used_ms: now_ms, shards: BTreeMap::new() }
        }
    };
    current.used_ms = now_ms;
    models.sort_by_key(|held| Reverse(held.used_ms));
    for dropped in models.split_off(models.len().min(CODE_EMBEDDING_RESIDENT_MODELS - 1)) {
        writes.delete_prefix(&CODE_EMBEDDINGS, &model_key(namespace, &dropped.model))?;
    }
    let mut merged = BTreeMap::new();
    for (shard, rows) in added {
        let held = snapshot.get(&CODE_EMBEDDINGS, &shard_key(namespace, model, *shard))?;
        let mut all = held.map_or_else(StoredEmbeddingShard::new, |record| record.value);
        all.extend(rows.clone());
        let bytes = all.values().map(|row| row.len() as u64 + ROW_OVERHEAD_BYTES).sum();
        current.shards.insert(*shard, StoredEmbeddingShardUse { bytes, used_ms: now_ms });
        merged.insert(*shard, all);
    }
    while current.bytes() > CODE_EMBEDDING_MODEL_BUDGET_BYTES {
        let oldest = current.shards.iter().min_by_key(|(shard, held)| (held.used_ms, **shard));
        let Some(shard) = oldest.map(|(shard, _)| *shard) else { break };
        current.shards.remove(&shard);
        merged.remove(&shard);
        writes.delete(&CODE_EMBEDDINGS, &shard_key(namespace, model, shard))?;
    }
    for (shard, rows) in &merged {
        writes.put(&CODE_EMBEDDINGS, &shard_key(namespace, model, *shard), rows)?;
    }
    models.push(current);
    writes.put_if(&CODE_EMBEDDING_MODELS, &key, version, &models)?;
    Ok((writes, ()))
}
