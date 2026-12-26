use std::path::Path;

use shared_errors::Result;
use shared_types::explain::StoredExplainAnswer;

use crate::cache_engine::{RebuildableEngine, cache_engine_path, with_existing_engine};
use crate::engine::{
    EXPLAIN_ANSWER_LAST_USE, EXPLAIN_ANSWER_USES, EXPLAIN_ANSWERS, Engine, RecordKey,
    RecordVersion, Snapshot, WriteSet,
};

pub const EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET: usize = 200;
pub const EXPLAIN_ANSWER_REPOSITORIES_BUDGET: usize = 64;
const USE_RESOLUTION_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplainAnswerKey {
    pub repository_id: String,
    pub service: String,
    pub account: String,
    pub scope: String,
    pub model: String,
    pub language: String,
    pub prompt: String,
}

impl ExplainAnswerKey {
    fn repository(&self) -> RecordKey {
        RecordKey::new().text(&self.repository_id)
    }

    fn record(&self) -> RecordKey {
        [&self.service, &self.account, &self.scope, &self.model, &self.language, &self.prompt]
            .into_iter()
            .fold(self.repository(), |key, part| key.text(part))
    }
}

pub fn get_explain_answer(
    engine: &Engine,
    key: &ExplainAnswerKey,
) -> Result<Option<StoredExplainAnswer>> {
    let record = engine.snapshot()?.get(&EXPLAIN_ANSWERS, &key.record())?;
    Ok(record.map(|record| record.value))
}

pub fn put_explain_answer(
    engine: &Engine,
    key: &ExplainAnswerKey,
    answer: &StoredExplainAnswer,
    now_ms: i64,
) -> Result<()> {
    let (repository, record) = (key.repository(), key.record());
    engine.update(|snapshot, writes| {
        writes.put(&EXPLAIN_ANSWERS, &record, answer)?;
        writes.put(&EXPLAIN_ANSWER_USES, &repository, &now_ms)?;
        writes.put(&EXPLAIN_ANSWER_LAST_USE, &record, &now_ms)?;
        evict_repository_overflow(snapshot, writes, &repository, &record)?;
        evict_stale_repositories(snapshot, writes, &repository)
    })
}

pub fn record_explain_answer_use(
    engine: &Engine,
    key: &ExplainAnswerKey,
    now_ms: i64,
) -> Result<()> {
    let (repository, record) = (key.repository(), key.record());
    engine.update(|snapshot, writes| {
        if snapshot.version(&EXPLAIN_ANSWERS, &record)? == RecordVersion::ABSENT {
            return Ok(());
        }
        let repository_recent = snapshot
            .get(&EXPLAIN_ANSWER_USES, &repository)?
            .is_some_and(|used| now_ms.saturating_sub(used.value) < USE_RESOLUTION_MS);
        if !repository_recent {
            writes.put(&EXPLAIN_ANSWER_USES, &repository, &now_ms)?;
        }
        writes.put(&EXPLAIN_ANSWER_LAST_USE, &record, &now_ms)
    })
}

pub fn forget_explain_answers(
    engine: &Engine,
    forget: impl Fn(&str) -> Result<bool>,
) -> Result<()> {
    engine.update(|snapshot, writes| {
        for repository in snapshot.keys_in_prefix(&EXPLAIN_ANSWER_USES, &RecordKey::new())? {
            if forget(&repository.single_text()?)? {
                forget_repository(writes, &repository)?;
            }
        }
        Ok(())
    })
}

pub fn forget_saved_explain_answers(
    app_data_dir: &Path,
    forget: impl Fn(&str) -> Result<bool>,
) -> Result<()> {
    if !cache_engine_path(app_data_dir).is_file() {
        return Ok(());
    }
    with_existing_engine(app_data_dir, RebuildableEngine::Cache, |engine| {
        forget_explain_answers(engine, forget)
    })
}

fn forget_repository(writes: &mut WriteSet, repository_key: &RecordKey) -> Result<()> {
    writes.delete_prefix(&EXPLAIN_ANSWERS, repository_key)?;
    writes.delete_prefix(&EXPLAIN_ANSWER_LAST_USE, repository_key)?;
    writes.delete(&EXPLAIN_ANSWER_USES, repository_key)?;
    Ok(())
}

fn evict_repository_overflow(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    repository: &RecordKey,
    written_key: &RecordKey,
) -> Result<()> {
    let mut entries = snapshot.keys_in_prefix(&EXPLAIN_ANSWERS, repository)?;
    entries.retain(|key| key != written_key);
    let settled_count = entries.len() + 1;
    if settled_count <= EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET {
        return Ok(());
    }
    let mut ranked = Vec::with_capacity(entries.len());
    for key in entries {
        let last_use = snapshot.get(&EXPLAIN_ANSWER_LAST_USE, &key)?.map(|record| record.value);
        ranked.push((last_use, key));
    }
    ranked.sort_by_key(|(last_use, _)| *last_use);
    let overflow = settled_count - EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET;
    for (_, key) in ranked.into_iter().take(overflow) {
        writes.delete(&EXPLAIN_ANSWERS, &key)?;
        writes.delete(&EXPLAIN_ANSWER_LAST_USE, &key)?;
    }
    Ok(())
}

fn evict_stale_repositories(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    current: &RecordKey,
) -> Result<()> {
    let mut repositories: Vec<(i64, RecordKey)> = snapshot
        .scan_prefix(&EXPLAIN_ANSWER_USES, &RecordKey::new())?
        .into_iter()
        .filter(|(key, _)| key != current)
        .map(|(key, record)| (record.value, key))
        .collect();
    if repositories.len() < EXPLAIN_ANSWER_REPOSITORIES_BUDGET {
        return Ok(());
    }
    repositories.sort_by_key(|(used_at, _)| *used_at);
    let overflow = repositories.len() + 1 - EXPLAIN_ANSWER_REPOSITORIES_BUDGET;
    for (_, key) in repositories.into_iter().take(overflow) {
        forget_repository(writes, &key)?;
    }
    Ok(())
}
