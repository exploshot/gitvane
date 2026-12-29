mod pointer;
mod queries;
pub(crate) mod records;
mod status;

pub use records::{AdvisoryPackage, MAX_CORPUS_PACKAGES, MAX_PACKAGE_RANGES};
pub use shared_types::MAX_ADVISORY_REJECTED_PACKAGES as MAX_CORPUS_REJECTED_PACKAGES;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{AdvisoryChanges, advisory_rejections_exceed};
use shared_types::{
    ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind,
    DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, Ecosystem, MAX_ADVISORY_CORPUS_BYTES,
    MIN_ADVISORY_CORPUS_BYTES,
};

use crate::engine::{
    ADVISORY_PACKAGES, ADVISORY_PROVENANCE, ADVISORY_REJECTED, DEFAULT_COMMIT_LIMITS, Engine,
    RecordKey, Snapshot, WriteSet, open_shared,
};
use crate::error::store_failure;
use crate::secure_fs::create_private_file;
use records::{AdvisoryProvenanceRecord, StoredAdvisoryPackage};

pub const ADVISORY_DATABASE_FILE_NAME: &str = "advisories.redb";
pub const MILLIS_PER_HOUR: i64 = 3_600_000;
const OPERATION: &str = "advisory_corpus";
const INVALID_STATE: &str = "invalid advisory corpus state";
const INVALID_PATH: &str = "corpus path must be bounded UTF-8";
const FUTURE_TIMESTAMP: &str = "corpus timestamp is in the future";
const MARKER_OVERHEAD_BYTES: u64 = 16;

pub struct AdvisoryStore {
    engine: Arc<Engine>,
    path: PathBuf,
    budget_bytes: u64,
}

pub struct AdvisoryReader {
    snapshot: Snapshot,
    now_millis: i64,
    published: bool,
}

fn open_engine(path: &Path) -> Result<Arc<Engine>> {
    open_shared(path, |path| {
        create_private_file(path)?;
        Engine::open_rebuildable(path, DEFAULT_COMMIT_LIMITS)
    })
}

impl AdvisoryStore {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        Self::open_with_budget(app_data_dir, DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES)
    }

    pub fn open_with_budget(app_data_dir: &Path, budget_bytes: u64) -> Result<Self> {
        validate_budget(budget_bytes)?;
        let path = app_data_dir.join(ADVISORY_DATABASE_FILE_NAME);
        let rendered = path.to_str().ok_or_else(|| invalid(INVALID_PATH))?;
        records::text(rendered, shared_types::MAX_DEPENDENCY_PATH_BYTES)?;
        let engine = open_engine(&path)?;
        check_budget(queries::occupied_bytes(&engine.snapshot()?)?, budget_bytes)?;
        Ok(Self { engine, path, budget_bytes })
    }

    pub fn occupied_bytes(&mut self) -> Result<u64> {
        queries::occupied_bytes(&self.engine.snapshot()?)
    }

    pub fn replace_ecosystem<I>(
        &mut self,
        ecosystem: Ecosystem,
        revision: &str,
        fetched_at_millis: i64,
        packages: I,
        markers: &[shared_types::RejectedAdvisoryPackage],
    ) -> Result<()>
    where
        I: IntoIterator<Item = Result<AdvisoryPackage>>,
    {
        records::revision(revision)?;
        if fetched_at_millis < 0 {
            return Err(invalid(INVALID_STATE));
        }
        records::validate_markers(ecosystem, markers)?;
        let budget = self.budget_bytes;
        let retained_bytes =
            queries::occupied_bytes_excluding(&self.engine.snapshot()?, ecosystem)?;
        let (mut grouped, grouped_bytes) =
            group_packages(ecosystem, packages, retained_bytes, budget)?;
        if grouped.is_empty() {
            return Err(invalid(records::EMPTY_CORPUS));
        }
        let aliases = queries::aliases_by_identifier(&grouped);
        self.engine.commit_optimistic(|snapshot| {
            let retained_bytes = queries::occupied_bytes_excluding(snapshot, ecosystem)?;
            let mut writes = WriteSet::new();
            writes.delete_prefix(&ADVISORY_PACKAGES, &queries::ecosystem_prefix(ecosystem))?;
            writes.delete_prefix(&ADVISORY_REJECTED, &queries::ecosystem_prefix(ecosystem))?;
            put_packages(&mut writes, ecosystem, &mut grouped, &aliases)?;
            let occupied =
                grouped_bytes.saturating_add(put_markers(&mut writes, ecosystem, markers)?);
            check_budget(occupied.saturating_add(retained_bytes), budget)?;
            writes.put(
                &ADVISORY_PROVENANCE,
                &queries::ecosystem_prefix(ecosystem),
                &AdvisoryProvenanceRecord {
                    revision: revision.to_string(),
                    fetched_at: fetched_at_millis,
                    advisory_count: u64::try_from(aliases.len()).map_err(database_error)?,
                    occupied_bytes: occupied,
                },
            )?;
            Ok((writes, ()))
        })
    }

    pub fn apply_changes(&mut self, ecosystem: Ecosystem, changes: AdvisoryChanges) -> Result<()> {
        records::revision(&changes.revision)?;
        records::revision(&changes.base_revision)?;
        records::validate_markers(ecosystem, &changes.rejected)?;
        if changes
            .packages
            .iter()
            .any(|package| !changes.identifiers.contains(&package.finding.identifier.primary))
        {
            return Err(invalid(INVALID_STATE));
        }
        let budget = self.budget_bytes;
        let (mut grouped, added_bytes) =
            group_packages(ecosystem, changes.packages.into_iter().map(Ok), 0, budget)?;
        let aliases = queries::aliases_by_identifier(&grouped);
        let prefix = queries::ecosystem_prefix(ecosystem);
        self.engine.commit_optimistic(|snapshot| {
            let current = snapshot
                .get(&ADVISORY_PROVENANCE, &prefix)?
                .filter(|record| {
                    record.value.revision == changes.base_revision
                        && record.value.fetched_at <= changes.fetched_at_millis
                })
                .ok_or_else(|| invalid(INVALID_STATE))?;
            let mut writes = WriteSet::new();
            let mut removed = BTreeSet::new();
            let mut removed_bytes = 0u64;
            for (key, record) in snapshot.scan_prefix(&ADVISORY_PACKAGES, &prefix)? {
                let [_, name, identifier] = key_texts(&key)?;
                if changes.identifiers.contains(&identifier) {
                    let bytes = record.value.finding_json.len() + name.len() + identifier.len();
                    removed_bytes = removed_bytes.saturating_add(bytes as u64);
                    writes.delete(&ADVISORY_PACKAGES, &key)?;
                    removed.insert(identifier);
                }
            }
            let mut kept_markers = 0usize;
            let mut rejected_identifiers = BTreeSet::new();
            for (key, record) in snapshot.scan_prefix(&ADVISORY_REJECTED, &prefix)? {
                let (identifier, _) = record.value;
                if changes.identifiers.contains(&identifier) {
                    let [_, name, _] = key_texts(&key)?;
                    let bytes = name.len() + identifier.len();
                    removed_bytes =
                        removed_bytes.saturating_add(bytes as u64 + MARKER_OVERHEAD_BYTES);
                    writes.delete(&ADVISORY_REJECTED, &key)?;
                } else {
                    kept_markers += 1;
                    rejected_identifiers.insert(identifier);
                }
            }
            if kept_markers + changes.rejected.len() > shared_types::MAX_ADVISORY_REJECTED_PACKAGES
            {
                return Err(invalid(records::COUNT_EXCEEDED));
            }
            put_packages(&mut writes, ecosystem, &mut grouped, &aliases)?;
            let marker_bytes = put_markers(&mut writes, ecosystem, &changes.rejected)?;
            let advisory_count = u64::try_from(removed.len())
                .ok()
                .and_then(|removed| current.value.advisory_count.checked_sub(removed))
                .and_then(|kept| kept.checked_add(aliases.len() as u64))
                .ok_or_else(|| invalid(INVALID_STATE))?;
            let rejected_records =
                (rejected_identifiers.len() as u64).saturating_add(changes.rejected_records);
            if advisory_count == 0 || advisory_rejections_exceed(advisory_count, rejected_records) {
                return Err(invalid(records::REJECTIONS_EXCEEDED));
            }
            let occupied_bytes = current
                .value
                .occupied_bytes
                .saturating_sub(removed_bytes)
                .saturating_add(added_bytes)
                .saturating_add(marker_bytes);
            let retained_bytes = queries::occupied_bytes_excluding(snapshot, ecosystem)?;
            check_budget(occupied_bytes.saturating_add(retained_bytes), budget)?;
            writes.put_if(
                &ADVISORY_PROVENANCE,
                &prefix,
                current.version,
                &AdvisoryProvenanceRecord {
                    revision: changes.revision.clone(),
                    fetched_at: changes.fetched_at_millis,
                    advisory_count,
                    occupied_bytes,
                },
            )?;
            Ok((writes, ()))
        })
    }

    pub fn reader(&self, now_millis: i64) -> Result<AdvisoryReader> {
        Ok(AdvisoryReader { snapshot: self.engine.snapshot()?, now_millis, published: false })
    }

    pub fn revalidate_ecosystem(
        &mut self,
        ecosystem: Ecosystem,
        revision: &str,
        fetched_at_millis: i64,
    ) -> Result<()> {
        records::revision(revision)?;
        if fetched_at_millis < 0 {
            return Err(invalid(INVALID_STATE));
        }
        self.engine.commit_optimistic(|snapshot| {
            queries::revalidate(snapshot, ecosystem, revision, fetched_at_millis)
                .map(|writes| (writes, ()))
        })
    }

    pub fn provenance(
        &mut self,
        ecosystem: Ecosystem,
        now_millis: i64,
    ) -> Result<AdvisoryProvenance> {
        read_provenance(&self.engine.snapshot()?, ecosystem, now_millis)
    }
}

impl AdvisoryReader {
    pub fn provenance(&self, ecosystem: Ecosystem) -> Result<AdvisoryProvenance> {
        read_provenance(&self.snapshot, ecosystem, self.now_millis)
    }

    fn admitted(&mut self, ecosystem: Ecosystem, name: &str) -> Result<AdvisoryProvenance> {
        records::text(name, shared_types::MAX_DEPENDENCY_NAME_BYTES)?;
        if !self.published {
            pointer::validate_pointer(&self.snapshot)?;
            self.published = true;
        }
        self.provenance(ecosystem)
    }

    pub fn rejected_identifiers(
        &mut self,
        ecosystem: Ecosystem,
        name: &str,
    ) -> Result<Vec<String>> {
        if self.admitted(ecosystem, name)?.freshness != AdvisoryFreshness::Fresh {
            return Err(invalid(INVALID_STATE));
        }
        queries::rejected_identifiers(&self.snapshot, ecosystem, name)
    }

    pub fn lookup(
        &mut self,
        ecosystem: Ecosystem,
        name: &str,
    ) -> Result<Vec<shared_types::AdvisoryFinding>> {
        let provenance = self.admitted(ecosystem, name)?;
        match provenance.freshness {
            AdvisoryFreshness::Fresh => queries::lookup(&self.snapshot, ecosystem, name),
            AdvisoryFreshness::Stale => {
                let fetched = provenance.fetched_at_millis.ok_or_else(|| invalid(INVALID_STATE))?;
                let age =
                    self.now_millis.checked_sub(fetched).ok_or_else(|| invalid(INVALID_STATE))?
                        / MILLIS_PER_HOUR;
                Err(Error::DependencyInsights {
                    reason: DependencyInsightsRejection::CorpusStaleBeyondHorizon {
                        age_hours: u64::try_from(age).map_err(database_error)?,
                        horizon_hours: u64::from(ADVISORY_FRESHNESS_HORIZON_HOURS),
                    },
                })
            }
            AdvisoryFreshness::Absent => {
                Err(Error::DependencyInsights { reason: DependencyInsightsRejection::CorpusAbsent })
            }
            AdvisoryFreshness::Invalid => Err(invalid(INVALID_STATE)),
        }
    }
}

type GroupedPackages = BTreeMap<(String, String), AdvisoryPackage>;

fn group_packages<I>(
    ecosystem: Ecosystem,
    packages: I,
    retained_bytes: u64,
    budget: u64,
) -> Result<(GroupedPackages, u64)>
where
    I: IntoIterator<Item = Result<AdvisoryPackage>>,
{
    let mut grouped: BTreeMap<(String, String), AdvisoryPackage> = BTreeMap::new();
    let mut first_name_by_identifier: BTreeMap<String, String> = BTreeMap::new();
    let mut grouped_bytes = 0u64;
    for (position, package) in packages.into_iter().enumerate() {
        if position >= MAX_CORPUS_PACKAGES {
            return Err(invalid(records::COUNT_EXCEEDED));
        }
        let package = package?;
        records::validate(&package)?;
        let identifier = package.finding.identifier.primary.clone();
        let name = ecosystem.package_key(&package.name);
        let key = (identifier.clone(), name.clone());
        if let Some(group) = grouped.get_mut(&key) {
            let before = records::grouped_package_bytes(group)?;
            records::merge(group, package)?;
            let after = records::grouped_package_bytes(group)?;
            grouped_bytes = grouped_bytes
                .checked_sub(before)
                .and_then(|bytes| bytes.checked_add(after))
                .ok_or_else(|| invalid(records::COUNT_EXCEEDED))?;
        } else {
            match first_name_by_identifier.get(&identifier) {
                Some(first) => {
                    let consistent =
                        grouped.get(&(identifier, first.clone())).is_some_and(|known| {
                            records::same_metadata(&known.finding, &package.finding)
                        });
                    if !consistent {
                        return Err(invalid(records::METADATA_MISMATCH));
                    }
                }
                None => {
                    first_name_by_identifier.insert(identifier, name);
                }
            }
            grouped_bytes = grouped_bytes
                .checked_add(records::grouped_package_bytes(&package)?)
                .ok_or_else(|| invalid(records::COUNT_EXCEEDED))?;
            grouped.insert(key, package);
        }
        check_budget(grouped_bytes.saturating_add(retained_bytes), budget)?;
    }
    Ok((grouped, grouped_bytes))
}

fn put_packages(
    writes: &mut WriteSet,
    ecosystem: Ecosystem,
    grouped: &mut GroupedPackages,
    aliases: &BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    for ((identifier, name), package) in grouped {
        if let Some(union) = aliases.get(identifier) {
            package.finding.identifier.aliases = union.iter().cloned().collect();
        }
        writes.put(
            &ADVISORY_PACKAGES,
            &queries::package_key(ecosystem, name, identifier),
            &StoredAdvisoryPackage {
                name: package.name.clone(),
                finding_json: serde_json::to_string(&package.finding).map_err(database_error)?,
            },
        )?;
    }
    Ok(())
}

fn put_markers(
    writes: &mut WriteSet,
    ecosystem: Ecosystem,
    markers: &[shared_types::RejectedAdvisoryPackage],
) -> Result<u64> {
    let mut bytes = 0u64;
    let mut inserted = BTreeSet::new();
    for marker in markers {
        let name = marker.ecosystem.package_key(&marker.name);
        if !inserted.insert((name.clone(), marker.identifier.as_str())) {
            continue;
        }
        bytes = bytes
            .saturating_add(marker.name.len() as u64)
            .saturating_add(marker.identifier.len() as u64)
            .saturating_add(MARKER_OVERHEAD_BYTES);
        writes.put(
            &ADVISORY_REJECTED,
            &queries::rejected_key(ecosystem, &name, &marker.identifier),
            &(marker.identifier.clone(), marker.reason_code.name().to_string()),
        )?;
    }
    Ok(bytes)
}

fn key_texts(key: &RecordKey) -> Result<[String; 3]> {
    <[String; 3]>::try_from(key.texts()?).map_err(|_| invalid(INVALID_STATE))
}

fn validate_budget(bytes: u64) -> Result<()> {
    if !(MIN_ADVISORY_CORPUS_BYTES..=MAX_ADVISORY_CORPUS_BYTES).contains(&bytes) {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::CorpusBudgetOutOfRange {
                bytes,
                minimum: MIN_ADVISORY_CORPUS_BYTES,
                maximum: MAX_ADVISORY_CORPUS_BYTES,
            },
        });
    }
    Ok(())
}

fn check_budget(bytes: u64, limit: u64) -> Result<()> {
    if bytes > limit {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::BundleOverBudget { bytes, limit },
        });
    }
    Ok(())
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: ADVISORY_DATABASE_FILE_NAME.to_string(),
            detail: detail.to_string(),
        },
    }
}

fn database_error<E: std::error::Error>(error: E) -> Error {
    store_failure("decode", OPERATION, &error.to_string())
}

fn read_provenance(
    snapshot: &Snapshot,
    ecosystem: Ecosystem,
    now_millis: i64,
) -> Result<AdvisoryProvenance> {
    match queries::provenance(snapshot, ecosystem)? {
        None => Ok(AdvisoryProvenance::default()),
        Some(row) => {
            records::revision(&row.revision)?;
            if row.fetched_at < 0 {
                return Err(invalid(INVALID_STATE));
            }
            let age =
                now_millis.checked_sub(row.fetched_at).ok_or_else(|| invalid(INVALID_STATE))?;
            if age < 0 {
                return Err(invalid(FUTURE_TIMESTAMP));
            }
            let freshness = if age > i64::from(ADVISORY_FRESHNESS_HORIZON_HOURS) * MILLIS_PER_HOUR {
                AdvisoryFreshness::Stale
            } else {
                AdvisoryFreshness::Fresh
            };
            Ok(AdvisoryProvenance {
                source: AdvisorySourceKind::OsvBulkExport,
                bundle_revision_sha256: Some(row.revision),
                fetched_at_millis: Some(row.fetched_at),
                freshness,
            })
        }
    }
}
