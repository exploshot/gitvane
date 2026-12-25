use shared_errors::Result;
use shared_types::explain::StoredExplainAnswer;

use crate::engine::{EXPLAIN_ANSWER_USES, EXPLAIN_ANSWERS, Engine, RecordKey, Snapshot, WriteSet};

pub const EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET: usize = 200;
pub const EXPLAIN_ANSWER_REPOSITORIES_BUDGET: usize = 64;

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
        evict_repository_overflow(snapshot, writes, repository_id)?;
        evict_stale_repositories(snapshot, writes, repository_id)?;
        Ok(())
    })
}

pub fn forget_explain_answers(engine: &Engine, repository_id: &str) -> Result<()> {
    let key = repository_prefix(repository_id);
    engine.update(|_, writes| forget_repository(writes, &key))
}

fn forget_repository(writes: &mut WriteSet, repository_key: &RecordKey) -> Result<()> {
    writes.delete_prefix(&EXPLAIN_ANSWERS, repository_key)?;
    writes.delete(&EXPLAIN_ANSWER_USES, repository_key)?;
    Ok(())
}

fn evict_repository_overflow(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    repository_id: &str,
) -> Result<()> {
    let prefix = repository_prefix(repository_id);
    let mut entries = snapshot.scan_prefix(&EXPLAIN_ANSWERS, &prefix)?;
    if entries.len() <= EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET {
        return Ok(());
    }
    entries.sort_by_key(|(_, record)| record.value.set_at_ms);
    let overflow = entries.len() - EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET;
    for (key, _) in entries.into_iter().take(overflow) {
        writes.delete(&EXPLAIN_ANSWERS, &key)?;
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
    if repositories.len() + 1 <= EXPLAIN_ANSWER_REPOSITORIES_BUDGET {
        return Ok(());
    }
    repositories.sort_by_key(|(used_at, _)| *used_at);
    let overflow = repositories.len() + 1 - EXPLAIN_ANSWER_REPOSITORIES_BUDGET;
    for (_, key) in repositories.into_iter().take(overflow) {
        forget_repository(writes, &key)?;
    }
    Ok(())
}
