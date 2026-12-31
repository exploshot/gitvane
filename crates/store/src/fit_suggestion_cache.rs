use shared_errors::Result;
use shared_types::StoredFitSuggestions;

use crate::engine::{Engine, FIT_SUGGESTIONS, RecordKey};

pub const FIT_SUGGESTIONS_BUDGET: usize = 200;

fn record(repository_id: &str, head_oid: &str) -> RecordKey {
    RecordKey::new().text(repository_id).text(head_oid)
}

pub fn get_fit_suggestions(
    engine: &Engine,
    repository_id: &str,
    head_oid: &str,
) -> Result<Option<StoredFitSuggestions>> {
    let found = engine.snapshot()?.get(&FIT_SUGGESTIONS, &record(repository_id, head_oid))?;
    Ok(found.map(|record| record.value))
}

pub fn put_fit_suggestions(
    engine: &Engine,
    repository_id: &str,
    head_oid: &str,
    suggestions: &StoredFitSuggestions,
) -> Result<()> {
    let written = record(repository_id, head_oid);
    engine.update(|snapshot, writes| {
        writes.put(&FIT_SUGGESTIONS, &written, suggestions)?;
        let mut others = snapshot.keys_in_prefix(&FIT_SUGGESTIONS, &RecordKey::new())?;
        others.retain(|key| key != &written);
        let overflow = (others.len() + 1).saturating_sub(FIT_SUGGESTIONS_BUDGET);
        if overflow == 0 {
            return Ok(());
        }
        let mut ranked = Vec::with_capacity(others.len());
        for key in others {
            let saved = snapshot.get(&FIT_SUGGESTIONS, &key)?.map(|found| found.value.saved_at_ms);
            ranked.push((saved, key));
        }
        ranked.sort_by_key(|(saved, _)| *saved);
        for (_, key) in ranked.into_iter().take(overflow) {
            writes.delete(&FIT_SUGGESTIONS, &key)?;
        }
        Ok(())
    })
}
