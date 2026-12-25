use shared_errors::Result;
use shared_types::explain::StoredExplainAnswer;

use crate::engine::{EXPLAIN_ANSWERS, Engine, RecordKey, WriteSet};

fn answer_key(repository_id: &str, scope_key: &str, model: &str, language: &str) -> RecordKey {
    RecordKey::new().text(repository_id).text(scope_key).text(model).text(language)
}

pub fn get_explain_answer(
    engine: &Engine,
    repository_id: &str,
    scope_key: &str,
    model: &str,
    language: &str,
) -> Result<Option<StoredExplainAnswer>> {
    let key = answer_key(repository_id, scope_key, model, language);
    let record = engine.snapshot()?.get(&EXPLAIN_ANSWERS, &key)?.map(|record| record.value);
    Ok(record.filter(|answer| answer.model == model && answer.language == language))
}

pub fn put_explain_answer(
    engine: &Engine,
    repository_id: &str,
    scope_key: &str,
    answer: &StoredExplainAnswer,
) -> Result<()> {
    let key = answer_key(repository_id, scope_key, &answer.model, &answer.language);
    let mut set = WriteSet::new();
    set.put(&EXPLAIN_ANSWERS, &key, answer)?;
    engine.submit(set)?.wait()?;
    Ok(())
}
