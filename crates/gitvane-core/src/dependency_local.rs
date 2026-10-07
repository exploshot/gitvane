use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use dependency_insights::revision::{self, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DependencyAnalysisScope, DependencyComparison,
    DependencyInsight, DependencyInsightReport, DependencyInsightSelector,
    DependencyInsightSettings, Ecosystem, PackageSource,
};

const INVALID_REPOSITORY: &str = "repository identity is not UTF-8";
const INCOMPLETE_TREE: &str = "manifest tree listing exceeded its bound";
const DOCUMENT_LIMIT: &str = "revision documents exceeded their byte or count budget";
const MISSING_DOCUMENT: &str = "listed revision document is unavailable";
const BASE_REQUIRED: &str = "dependency comparison requires a base revision";
const OID_HEX_LENGTH: usize = 40;
const MIN_OID_PREFIX_LENGTH: usize = 4;
pub const MAX_ONLINE_SCAN_ROWS: usize = 1024;
const INVALID_VISIBLE_SELECTION: &str =
    "online scan requires distinct dependencies visible in the diff";

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: detail.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

pub fn validate_revisions(scope: &DependencyAnalysisScope) -> Result<()> {
    let validate = |revision: &str| {
        if !(MIN_OID_PREFIX_LENGTH..=OID_HEX_LENGTH).contains(&revision.len())
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(Error::RevisionInvalid { revision: revision.to_owned() });
        }
        Ok(())
    };
    validate(&scope.head_revision)?;
    if let Some(revision) = &scope.base_revision {
        validate(revision)?;
    }
    Ok(())
}

pub fn read_at(
    repo_path: &Path,
    scope: &DependencyAnalysisScope,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>)> {
    validate_revisions(scope)?;
    let path = repo_path.to_str().ok_or_else(|| revision::invalid(INVALID_REPOSITORY))?;
    let source = git_engine::RevisionBlobSource::open(path)?;
    let parse = |revision: &str| -> Result<Vec<DependencyInsight>> {
        let resolved = git_engine::resolve_commit_oid_prefix(path, revision)?;
        let reader = source.revision(&resolved)?;
        let names: BTreeSet<_> = revision::MANIFEST_NAMES
            .iter()
            .chain(&revision::RELATED_NAMES)
            .map(|name| (*name).to_owned())
            .collect();
        let listing = reader.list_blob_paths_by_name(&names)?;
        if listing.truncation != git_engine::RevisionTreeListingTruncation::Complete {
            return Err(revision::invalid(INCOMPLETE_TREE));
        }
        if listing.paths.len() > MAX_REVISION_DOCUMENTS {
            return Err(revision::invalid(DOCUMENT_LIMIT));
        }
        let mut documents = BTreeMap::new();
        let mut total = 0usize;
        for path in listing.paths {
            let bytes = reader
                .read_blob_bytes(&path)?
                .ok_or_else(|| revision::invalid(MISSING_DOCUMENT))?;
            total =
                total.checked_add(bytes.len()).ok_or_else(|| revision::invalid(DOCUMENT_LIMIT))?;
            if total > MAX_REVISION_BYTES {
                return Err(revision::invalid(DOCUMENT_LIMIT));
            }
            documents.insert(path, bytes);
        }
        revision::analyze(&documents, &scope.ecosystems)
    };
    let head = parse(&scope.head_revision)?;
    let base = match &scope.base_revision {
        Some(revision) => parse(revision)?,
        None => Vec::new(),
    };
    Ok((base, head))
}

pub(crate) fn now_millis() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| invalid(&error.to_string()))?;
    i64::try_from(elapsed.as_millis()).map_err(|error| invalid(&error.to_string()))
}

pub fn analyze_pair(
    repo_path: &Path,
    scope: &DependencyAnalysisScope,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>)> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    settings.validated()?;
    for ecosystem in &scope.ecosystems {
        settings.ecosystem_enabled(*ecosystem)?;
    }
    let (base, head) = read_at(repo_path, scope)?;
    let mut corpus =
        store::advisory::AdvisoryStore::open_with_budget(directory, settings.corpus_budget_bytes)?;
    let mut state =
        store::advisory::StateConnection::open(&directory.join(store::SQL_DATABASE_FILE_NAME))?;
    dependency_insights::matcher::match_pair(&mut corpus, &mut state, &base, &head, now_millis()?)
}

pub fn report(
    scope: DependencyAnalysisScope,
    insights: Vec<DependencyInsight>,
) -> Result<DependencyInsightReport> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    let provenance = dependency_insights::matcher::bundle_provenance(&insights)?;
    Ok(DependencyInsightReport {
        schema_version: DEPENDENCY_INSIGHTS_SCHEMA_VERSION,
        scope,
        insights,
        provenance,
        truncated: false,
    })
}

pub fn analyze(
    repo_path: &Path,
    scope: DependencyAnalysisScope,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<DependencyInsightReport> {
    let (_, head) = analyze_pair(repo_path, &scope, directory, settings)?;
    report(scope, head)
}

pub fn insight(
    repo_path: &Path,
    scope: &DependencyAnalysisScope,
    selector: &DependencyInsightSelector,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<DependencyInsight> {
    selector.validated()?;
    let (_, head) = analyze_pair(repo_path, scope, directory, settings)?;
    dependency_insights::selection::select(head, selector)
}

pub fn compare(
    repo_path: &Path,
    scope: &DependencyAnalysisScope,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<DependencyComparison> {
    if scope.base_revision.is_none() {
        return Err(invalid(BASE_REQUIRED));
    }
    let (base, head) = analyze_pair(repo_path, scope, directory, settings)?;
    dependency_insights::compare::compare_dependencies(&base, &head)
}

pub fn corpus_status(
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<shared_types::AdvisoryCorpusStatus> {
    settings.validated()?;
    store::advisory::AdvisoryStore::open_with_budget(directory, settings.corpus_budget_bytes)?
        .status_for_ecosystems(now_millis()?, &settings.enabled_ecosystems)
}

pub fn require_online(settings: &DependencyInsightSettings) -> Result<()> {
    require_online_with_host(settings, false)
}

pub fn require_online_with_host(
    settings: &DependencyInsightSettings,
    host_network_allowed: bool,
) -> Result<()> {
    settings.validated()?;
    if !settings.online_scan_enabled || (settings.offline_only && !host_network_allowed) {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::OnlineScanDisabled,
        });
    }
    Ok(())
}

pub fn configured_settings(sql: &store::SqlStore) -> Result<DependencyInsightSettings> {
    let settings = match store::get_app_settings(sql)? {
        Some(settings) => settings.dependency_insights,
        None => DependencyInsightSettings::default(),
    };
    settings.validated()?;
    Ok(settings)
}

pub fn release_cache_key(row: &DependencyInsight) -> (Ecosystem, String, String, Option<String>) {
    (
        row.identity.ecosystem,
        row.identity.name.clone(),
        row.declared.raw.clone(),
        row.resolved.as_ref().map(|resolved| resolved.version.clone()),
    )
}

pub fn visible_online_rows(
    insights: &[DependencyInsight],
    visible: &[DependencyInsightSelector],
) -> Result<Vec<usize>> {
    if visible.len() > MAX_ONLINE_SCAN_ROWS {
        return Err(invalid(INVALID_VISIBLE_SELECTION));
    }
    let mut selected = Vec::with_capacity(visible.len());
    for selector in visible {
        selector.validated()?;
        let mut matches = insights.iter().enumerate().filter(|(_, row)| selector.matches(row));
        let Some((index, _)) = matches.next() else {
            return Err(invalid(INVALID_VISIBLE_SELECTION));
        };
        if matches.next().is_some() || selected.contains(&index) {
            return Err(invalid(INVALID_VISIBLE_SELECTION));
        }
        selected.push(index);
    }
    Ok(selected)
}

pub async fn scan(
    repo_path: &Path,
    scope: DependencyAnalysisScope,
    visible: &[DependencyInsightSelector],
    directory: &Path,
    settings: &DependencyInsightSettings,
    state: &store::SqlStore,
    host_network_allowed: bool,
) -> Result<DependencyInsightReport> {
    require_online_with_host(settings, host_network_allowed)?;
    let (_, mut head) = analyze_pair(repo_path, &scope, directory, settings)?;
    let selected = visible_online_rows(&head, visible)?;
    let transport = providers::release::RegistryReleaseTransport::new(
        providers::release::ReqwestReleaseHttp::new()?,
    );
    let mut releases = BTreeMap::new();
    for (index, row) in head.iter_mut().enumerate() {
        if !selected.contains(&index) || row.identity.source != PackageSource::Registry {
            continue;
        }
        let mut current = configured_settings(state)?;
        require_online_with_host(&current, host_network_allowed)?;
        if host_network_allowed {
            current.offline_only = false;
        }
        current.ecosystem_enabled(row.identity.ecosystem)?;
        let key = release_cache_key(row);
        let release = match releases.get(&key) {
            Some(release) => Clone::clone(release),
            None => {
                let release = providers::release::lookup_release(
                    &current,
                    &row.identity,
                    &row.declared.raw,
                    row.resolved.as_ref().map(|resolved| resolved.version.as_str()),
                    &transport,
                )
                .await?;
                releases.insert(key, release.clone());
                release
            }
        };
        row.releases = release;
    }
    require_online_with_host(&configured_settings(state)?, host_network_allowed)?;
    report(scope, head)
}
