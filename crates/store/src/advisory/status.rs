use shared_errors::Result;
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind,
    DEPENDENCY_ECOSYSTEMS, Ecosystem, EcosystemAdvisoryCount,
};
use text_sources::copy;

use super::{AdvisoryStore, check_budget, invalid, pointer, queries, read_provenance};
use crate::engine::Snapshot;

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
        read_status_for_ecosystems(&self.engine.snapshot()?, budget, now_millis, ecosystems)
    }
}

pub(super) fn read_status(
    snapshot: &Snapshot,
    budget_bytes: u64,
    now_millis: i64,
) -> Result<AdvisoryCorpusStatus> {
    read_status_for_ecosystems(snapshot, budget_bytes, now_millis, &DEPENDENCY_ECOSYSTEMS)
}

pub(super) fn read_status_for_ecosystems(
    snapshot: &Snapshot,
    budget_bytes: u64,
    now_millis: i64,
    ecosystems: &[Ecosystem],
) -> Result<AdvisoryCorpusStatus> {
    if now_millis < 0 {
        return Err(invalid(copy::INVALID_STATE_STORE));
    }
    if ecosystems.iter().any(|ecosystem| !DEPENDENCY_ECOSYSTEMS.contains(ecosystem))
        || ecosystems
            .iter()
            .enumerate()
            .any(|(index, ecosystem)| ecosystems[..index].contains(ecosystem))
    {
        return Err(invalid(copy::INVALID_STATE_STORE));
    }
    let sourced: Vec<Ecosystem> =
        ecosystems.iter().copied().filter(|ecosystem| ecosystem.has_public_data()).collect();
    let mut freshness =
        if sourced.is_empty() { AdvisoryFreshness::Absent } else { AdvisoryFreshness::Fresh };
    let mut counts_by_ecosystem = Vec::new();
    let mut total = 0u64;
    for ecosystem in &sourced {
        let provenance = read_provenance(snapshot, *ecosystem, now_millis)?;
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
        let count =
            queries::provenance(snapshot, *ecosystem)?.map_or(0, |record| record.advisory_count);
        if (count == 0) != (provenance.freshness == AdvisoryFreshness::Absent) {
            return Err(invalid(copy::INVALID_STATE_STORE));
        }
        total = total.checked_add(count).ok_or_else(|| invalid(copy::INVALID_STATE_STORE))?;
        counts_by_ecosystem.push(EcosystemAdvisoryCount { ecosystem: *ecosystem, count });
    }
    let record_count = total;
    let occupied_bytes = queries::occupied_bytes(snapshot)?;
    check_budget(occupied_bytes, budget_bytes)?;
    let (bundle_revision_sha256, fetched_at_millis) =
        pointer::corpus_identity_for_ecosystems(snapshot, ecosystems)?;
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
