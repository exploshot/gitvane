use shared_errors::{Error, Result};
use shared_types::explain::StoredExplainAnswer;

use crate::engine::{
    EXPLAIN_ANSWER_LAST_USE, EXPLAIN_ANSWER_USES, EXPLAIN_ANSWERS, Engine, RecordKey, Snapshot,
    WriteSet,
};
use crate::error::store_failure;

pub const EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET: usize = 200;
pub const EXPLAIN_ANSWER_REPOSITORIES_BUDGET: usize = 64;
const USE_RESOLUTION_MS: i64 = 60 * 60 * 1000;
const MISSING_LAST_USE_OPERATION: &str = "evict_repository_overflow";

fn missing_last_use(key: &RecordKey) -> Error {
    store_failure(
        MISSING_LAST_USE_OPERATION,
        EXPLAIN_ANSWER_LAST_USE.name(),
        &format!("no last-use record for {key:?}"),
    )
}

fn repository_prefix(repository_id: &str) -> RecordKey {
    RecordKey::new().text(repository_id)
}

fn answer_key(
    repository_id: &str,
    service: &str,
    scope_key: &str,
    model: &str,
    language: &str,
) -> RecordKey {
    repository_prefix(repository_id).text(service).text(scope_key).text(model).text(language)
}

pub fn get_explain_answer(
    engine: &Engine,
    repository_id: &str,
    service: &str,
    scope_key: &str,
    model: &str,
    language: &str,
) -> Result<Option<StoredExplainAnswer>> {
    let key = answer_key(repository_id, service, scope_key, model, language);
    let record = engine.snapshot()?.get(&EXPLAIN_ANSWERS, &key)?.map(|record| record.value);
    Ok(record.filter(|answer| answer.model == model && answer.language == language))
}

pub fn put_explain_answer(
    engine: &Engine,
    repository_id: &str,
    service: &str,
    scope_key: &str,
    answer: &StoredExplainAnswer,
    now_ms: i64,
) -> Result<()> {
    engine.update(|snapshot, writes| {
        let key = answer_key(repository_id, service, scope_key, &answer.model, &answer.language);
        writes.put(&EXPLAIN_ANSWERS, &key, answer)?;
        writes.put(&EXPLAIN_ANSWER_USES, &repository_prefix(repository_id), &now_ms)?;
        writes.put(&EXPLAIN_ANSWER_LAST_USE, &key, &now_ms)?;
        evict_repository_overflow(snapshot, writes, repository_id, &key)?;
        evict_stale_repositories(snapshot, writes, repository_id)?;
        Ok(())
    })
}

pub fn record_explain_answer_use(
    engine: &Engine,
    repository_id: &str,
    service: &str,
    scope_key: &str,
    model: &str,
    language: &str,
    now_ms: i64,
) -> Result<()> {
    let repository_key = repository_prefix(repository_id);
    let answer_key = answer_key(repository_id, service, scope_key, model, language);
    engine.update(|snapshot, writes| {
        let repository_recent = snapshot
            .get(&EXPLAIN_ANSWER_USES, &repository_key)?
            .is_some_and(|used| now_ms.saturating_sub(used.value) < USE_RESOLUTION_MS);
        if !repository_recent {
            writes.put(&EXPLAIN_ANSWER_USES, &repository_key, &now_ms)?;
        }
        writes.put(&EXPLAIN_ANSWER_LAST_USE, &answer_key, &now_ms)?;
        Ok(())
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
    repository_id: &str,
    written_key: &RecordKey,
) -> Result<()> {
    let prefix = repository_prefix(repository_id);
    let mut entries = snapshot.scan_prefix(&EXPLAIN_ANSWERS, &prefix)?;
    entries.retain(|(key, _)| key != written_key);
    let settled_count = entries.len() + 1;
    if settled_count <= EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET {
        return Ok(());
    }
    let mut ranked = Vec::with_capacity(entries.len());
    for (key, _) in entries {
        let last_use = snapshot
            .get(&EXPLAIN_ANSWER_LAST_USE, &key)?
            .ok_or_else(|| missing_last_use(&key))?
            .value;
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
    current_repository_id: &str,
) -> Result<()> {
    let current_key = repository_prefix(current_repository_id);
    let mut repositories: Vec<(i64, RecordKey)> = snapshot
        .scan_prefix(&EXPLAIN_ANSWER_USES, &RecordKey::new())?
        .into_iter()
        .filter(|(key, _)| *key != current_key)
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
