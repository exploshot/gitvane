use diesel::SqliteConnection;
use shared_errors::Result;
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind,
    DEPENDENCY_ECOSYSTEMS, Ecosystem, EcosystemAdvisoryCount,
};

use super::{
    ADVISORY_DATABASE_FILE_NAME, AdvisoryStore, INVALID_STATE, OPERATION, check_budget, invalid,
    pointer, queries, read_provenance,
};
use crate::sql::error::transaction;

impl AdvisoryStore {
    pub fn status(&mut self, now_millis: i64) -> Result<AdvisoryCorpusStatus> {
        self.status_for_ecosystems(now_millis, &DEPENDENCY_ECOSYSTEMS)
    }

    pub fn status_for_ecosystems(
        &mut self,
        now_millis: i64,
        ecosystems: &[Ecosystem],
    ) -> Result<AdvisoryCorpusStatus> {
        let budget = self.budget_bytes;
        transaction(&mut self.connection, OPERATION, ADVISORY_DATABASE_FILE_NAME, |connection| {
            read_status_for_ecosystems(connection, budget, now_millis, ecosystems)
        })
    }
}

pub(super) fn read_status(
    connection: &mut SqliteConnection,
    budget_bytes: u64,
    now_millis: i64,
) -> Result<AdvisoryCorpusStatus> {
    read_status_for_ecosystems(connection, budget_bytes, now_millis, &DEPENDENCY_ECOSYSTEMS)
}

pub(super) fn read_status_for_ecosystems(
    connection: &mut SqliteConnection,
    budget_bytes: u64,
    now_millis: i64,
    ecosystems: &[Ecosystem],
) -> Result<AdvisoryCorpusStatus> {
    if now_millis < 0 {
        return Err(invalid(INVALID_STATE));
    }
    if ecosystems.iter().any(|ecosystem| !DEPENDENCY_ECOSYSTEMS.contains(ecosystem))
        || ecosystems
            .iter()
            .enumerate()
            .any(|(index, ecosystem)| ecosystems[..index].contains(ecosystem))
    {
        return Err(invalid(INVALID_STATE));
    }
    let mut freshness =
        if ecosystems.is_empty() { AdvisoryFreshness::Absent } else { AdvisoryFreshness::Fresh };
    let mut counts_by_ecosystem = Vec::new();
    let mut total = 0u64;
    for ecosystem in ecosystems {
        let provenance = read_provenance(connection, *ecosystem, now_millis)?;
        freshness = match (freshness, provenance.freshness) {
            (AdvisoryFreshness::Invalid, _) | (_, AdvisoryFreshness::Invalid) => {
                AdvisoryFreshness::Invalid
            }
            (AdvisoryFreshness::Absent, _) | (_, AdvisoryFreshness::Absent) => {
                AdvisoryFreshness::Absent
            }
            (AdvisoryFreshness::Stale, _) | (_, AdvisoryFreshness::Stale) => {
                AdvisoryFreshness::Stale
            }
            (AdvisoryFreshness::Fresh, AdvisoryFreshness::Fresh) => AdvisoryFreshness::Fresh,
        };
        let count = queries::ecosystem_count(connection, *ecosystem)?;
        if (count == 0) != (provenance.freshness == AdvisoryFreshness::Absent) {
            return Err(invalid(INVALID_STATE));
        }
        total = total.checked_add(count).ok_or_else(|| invalid(INVALID_STATE))?;
        counts_by_ecosystem.push(EcosystemAdvisoryCount { ecosystem: *ecosystem, count });
    }
    let record_count = total;
    let occupied_bytes = queries::occupied_bytes(connection)?;
    check_budget(occupied_bytes, budget_bytes)?;
    let (bundle_revision_sha256, fetched_at_millis) =
        pointer::corpus_identity_for_ecosystems(connection, ecosystems)?;
    Ok(AdvisoryCorpusStatus {
        provenance: AdvisoryProvenance {
            source: AdvisorySourceKind::OsvBulkExport,
            bundle_revision_sha256,
            fetched_at_millis,
            freshness,
        },
        record_count,
        occupied_bytes,
        budget_bytes,
        counts_by_ecosystem,
    })
}
