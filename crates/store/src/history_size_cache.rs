use shared_errors::Result;
use shared_types::repository_insights::{HistorySizeReport, SIZE_INSIGHT_SCHEMA_VERSION};

use crate::engine::{Engine, HISTORY_SIZE_REPORT, RecordKey, WriteSet};

fn report_key(repository_id: &str) -> RecordKey {
    RecordKey::new().text(repository_id)
}

pub fn get_history_size_report(
    engine: &Engine,
    repository_id: &str,
    snapshot: &str,
) -> Result<Option<HistorySizeReport>> {
    let record = engine.snapshot()?.get(&HISTORY_SIZE_REPORT, &report_key(repository_id))?;
    Ok(record.map(|record| record.value).filter(|report| {
        report.schema_version == SIZE_INSIGHT_SCHEMA_VERSION && report.snapshot == snapshot
    }))
}

pub fn put_history_size_report(
    engine: &Engine,
    repository_id: &str,
    report: &HistorySizeReport,
) -> Result<()> {
    let mut set = WriteSet::new();
    set.put(&HISTORY_SIZE_REPORT, &report_key(repository_id), report)?;
    engine.submit(set)?.wait()?;
    Ok(())
}
