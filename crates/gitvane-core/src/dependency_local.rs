use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub use dependency_insights::compare::same_package;
use dependency_insights::compare::withhold_unread;
use dependency_insights::inventory::diff_inventories;
use dependency_insights::license_diff::{LicenseDocuments, annotate_licenses, package_concerns};
use dependency_insights::license_source::{is_license_rule, is_license_source, license_sources};
use dependency_insights::locate::awaits_installed_license;
use dependency_insights::policy::{
    RiskGroup, StatusInput, UpdateKind, UpdateStatus, evaluate, parse_version, risk_group,
    update_kind,
};
use dependency_insights::revision;
use engine_git::RevisionBlobSource;
use futures_util::stream::{FuturesUnordered, StreamExt};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    CONAN_LOCK, GO_WORK_FILE, NUGET_CENTRAL_FILE, PYTHON_PROJECT_FILE, VCPKG_CONFIGURATION,
    known_version, notice_blocks,
};
use shared_types::dependency_insights::{
    INSTALLED_LICENSE_CACHE_KEY, RELEASE_CACHE_MAX_AGE_SECONDS,
};
use shared_types::{
    AdvisoryFreshness, AdvisoryIdentifier, AdvisoryProvenance, ConstraintKind,
    DEPENDENCY_ECOSYSTEMS, DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DeclaredConstraint,
    DependencyAnalysisScope, DependencyComparison, DependencyIdentity, DependencyInsight,
    DependencyInsightReport, DependencyInsightSelector, DependencyInsightSettings,
    DependencyInsightStatus, DependencyInventory, DependencyInventoryDiff,
    DependencyInventoryOutcome, DependencyInventoryRead, DependencyNode, DependencyNotice,
    DependencyPolicyState, DependencyReadLimit, DependencyRelation, DependencyRevision,
    DependencyTreeView, DependencyUnavailable, DependencyUnsupportedReason, DiffTarget, Ecosystem,
    LicenseConcern, PackageLicenseConcern, PackageSource, ReleaseAvailability, ReleaseState,
    ResolutionState, ResolvedVersion, WorkingFileRead, WorkingFileUnavailable,
};
use store::engine::{Engine, Snapshot};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dependency_reads::{
    UNREADABLE_DEPENDENCY_DOCUMENT, fetch_dependency_inventory, fetch_dependency_tree,
    list_documents, local_insight_licenses, origin_documents,
    stored_inventory as read_stored_inventory,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::dependency_policy::MILLIS_PER_DAY;
use crate::dependency_requests::{begin_request, requests};

const INCOMPLETE_TREE: &str = "manifest tree listing exceeded its bound";
const DOCUMENT_LIMIT: &str = "revision documents exceeded their byte or count budget";
const REGULAR_FILE_MODE: &str = "100";
const BASE_REQUIRED: &str = "dependency comparison requires a base revision";
const DEPENDENCY_NOT_FOUND: &str = "no dependency with that name at the revision";
const DEPENDENCY_AMBIGUOUS: &str = "dependency name is ambiguous; pass --manifest or --resolved";
const MAX_EXPLAINED_VERSIONS: usize = 32;
pub const MAX_ONLINE_SCAN_ROWS: usize = 1024;
pub const ONLINE_BATCH_ROWS: usize = 50;
const RELEASE_LOOKUP_CONCURRENCY: usize = 8;
pub const LIST_ROW_LIMIT: usize = 256;
const LIST_FINDINGS_PER_ROW: usize = 16;
const RELEASE_INCIDENT_SCOPE: &str = "registry";
const NO_STABLE_RELEASE: &str = "some dependencies have no stable release";
pub const DEPENDENCY_SOURCE_FILES: [&str; 18] = [
    GO_WORK_FILE,
    PYTHON_PROJECT_FILE,
    "uv.lock",
    "poetry.lock",
    "uv.toml",
    "pdm.toml",
    "pip.conf",
    "pip.ini",
    "packages.lock.json",
    NUGET_CENTRAL_FILE,
    "package.json",
    "Cargo.toml",
    "pnpm-lock.yaml",
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    CONAN_LOCK,
    VCPKG_CONFIGURATION,
];
const STATUS_PRIORITY: [DependencyInsightStatus; 7] = [
    DependencyInsightStatus::Failed,
    DependencyInsightStatus::Vulnerable,
    DependencyInsightStatus::Stale,
    DependencyInsightStatus::Offline,
    DependencyInsightStatus::Unsupported,
    DependencyInsightStatus::Unknown,
    DependencyInsightStatus::Clear,
];
const DIFF_SELECTION_ID: &str = "gitvane-diff";
const DIFF_GENERATION: u32 = 1;
const INVENTORY_OPERATION: &str = "dependency_inventory";
pub const WORKING_BASE_REVISION: &str = "HEAD";
const WORKING_OPERATION: &str = "dependency_working_tree";
const LOCAL_OPERATION: &str = "dependency_local";
const PERIOD_OPERATION: &str = "dependency_period";
const TRANSITIVE_LOCKFILE_MISSING: &str = "transitive dependency has no lockfile path";
const MATCH_WORKER: &str = "dependency matching worker failed";
const INVALID_VISIBLE_SELECTION: &str =
    "online scan requires distinct dependencies visible in the diff";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyFileSummary {
    pub path: String,
    pub status: Option<DependencyInsightStatus>,
    pub freshness: AdvisoryFreshness,
    pub dependencies: usize,
    pub advisories: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDiffSummary {
    pub files: Vec<DependencyFileSummary>,
    pub insights: Vec<DependencyInsight>,
    pub notices: Vec<DependencyNotice>,
    pub incomplete: Option<DependencyReadLimit>,
    pub unavailable: Option<DependencyUnavailable>,
    pub offline: bool,
    pub changes: Vec<DependencyChange>,
    pub license_concerns: Vec<PackageLicenseConcern>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyChange {
    pub before: DependencyInsight,
    pub fixed: Vec<AdvisoryIdentifier>,
}

impl DependencyDiffSummary {
    pub fn compare_with(mut self, base: Vec<DependencyInsight>) -> Result<Self> {
        self.changes = base
            .into_iter()
            .map(|before| {
                let after: Vec<_> = self
                    .insights
                    .iter()
                    .filter(|after| same_package(&before, after))
                    .cloned()
                    .collect();
                let compared = compare_pair(std::slice::from_ref(&before), &after, None)?;
                Ok(DependencyChange { before, fixed: compared.fixed })
            })
            .collect::<Result<_>>()?;
        Ok(self)
    }
}

pub fn is_dependency_source(path: &str) -> bool {
    let file_name = path.rsplit('/').next();
    file_name.is_some_and(|file| {
        DEPENDENCY_SOURCE_FILES.contains(&file)
            || DEPENDENCY_ECOSYSTEMS.iter().any(|ecosystem| ecosystem.is_manifest(file))
    })
}

fn belongs_to_file(insight: &DependencyInsight, path: &str) -> bool {
    insight.identity.manifest_path == path
        || insight.resolved.as_ref().is_some_and(|resolved| resolved.lockfile_path == path)
}

fn file_insights(path: &str, head: &[DependencyInsight]) -> Vec<DependencyInsight> {
    head.iter().filter(|insight| belongs_to_file(insight, path)).cloned().collect()
}

fn unchanged_in(base: &[DependencyInsight], row: &DependencyInsight) -> bool {
    base.iter().any(|earlier| {
        earlier.identity == row.identity
            && earlier.declared.raw == row.declared.raw
            && earlier.resolved.as_ref().map(|resolved| &resolved.version)
                == row.resolved.as_ref().map(|resolved| &resolved.version)
    })
}

fn selector_of(row: &DependencyInsight) -> DependencyInsightSelector {
    DependencyInsightSelector {
        identity: row.identity.clone(),
        version: row.resolved.as_ref().map(|resolved| resolved.version.clone()),
    }
}

fn is_outdated(row: &DependencyInsight) -> Result<bool> {
    match &row.resolved {
        Some(resolved) => {
            let ecosystem = row.identity.ecosystem;
            Ok(release_update(ecosystem, &row.releases, &resolved.version)?.is_some())
        }
        None => Ok(false),
    }
}

pub fn distinct_rows(rows: &mut Vec<DependencyInsight>) {
    let mut seen = HashSet::new();
    rows.retain(|row| {
        let key = (row.identity.clone(), row.resolved.as_ref().map(|r| r.version.clone()));
        seen.insert(key)
    });
}

pub fn list_nodes(nodes: Vec<DependencyNode>, transitive: bool) -> Vec<DependencyNode> {
    nodes
        .into_iter()
        .filter(|node| transitive && matches!(node.relation, DependencyRelation::Transitive { .. }))
        .collect()
}

pub fn truncate_listing(
    rows: &mut Vec<DependencyInsight>,
    nodes: &mut Vec<DependencyNode>,
) -> bool {
    let truncated = rows.len() > LIST_ROW_LIMIT
        || nodes.len() > LIST_ROW_LIMIT
        || rows.iter().any(|row| row.findings.len() > LIST_FINDINGS_PER_ROW);
    rows.truncate(LIST_ROW_LIMIT);
    nodes.truncate(LIST_ROW_LIMIT);
    for row in rows {
        row.findings.truncate(LIST_FINDINGS_PER_ROW);
    }
    truncated
}

pub fn registry_selectors(rows: &[DependencyInsight]) -> (Vec<DependencyInsightSelector>, bool) {
    let mut selectors: Vec<DependencyInsightSelector> =
        rows.iter().filter(|row| row.identity.has_release_source()).map(selector_of).collect();
    let capped = selectors.len() > MAX_ONLINE_SCAN_ROWS;
    selectors.truncate(MAX_ONLINE_SCAN_ROWS);
    (selectors, capped)
}

pub fn filter_rows(
    rows: &mut Vec<DependencyInsight>,
    vulnerable: bool,
    outdated: bool,
) -> Result<()> {
    let mut retained = Vec::with_capacity(rows.len());
    for row in rows.drain(..) {
        if (!vulnerable || row.status == DependencyInsightStatus::Vulnerable)
            && (!outdated || is_outdated(&row)?)
        {
            retained.push(row);
        }
    }
    *rows = retained;
    Ok(())
}

struct IdentitySelector<'a> {
    name: &'a str,
    manifest: Option<&'a str>,
    version: Option<&'a str>,
}

impl IdentitySelector<'_> {
    fn selects(&self, identity: &DependencyIdentity, resolved: Option<&str>) -> bool {
        identity.ecosystem.same_package(&identity.name, self.name)
            && self.manifest.is_none_or(|path| path == identity.manifest_path)
            && (self.version.is_none() || self.version == resolved)
    }

    fn direct(&self, rows: Vec<DependencyInsight>) -> Vec<DependencyIdentity> {
        rows.into_iter()
            .filter(|row| {
                let resolved = row.resolved.as_ref().map(|found| found.version.as_str());
                self.selects(&row.identity, resolved)
            })
            .map(|row| row.identity)
            .collect()
    }

    fn locked(&self, nodes: Vec<DependencyNode>) -> Vec<DependencyIdentity> {
        nodes
            .into_iter()
            .filter(|node| self.selects(&node.identity, Some(node.resolved_version.as_str())))
            .map(|node| node.identity)
            .collect()
    }
}

pub fn locked_identities(
    direct: Vec<DependencyInsight>,
    inventory: DependencyInventory,
    name: &str,
    manifest: Option<&str>,
    version: Option<&str>,
    incomplete: Option<DependencyReadLimit>,
) -> Result<Vec<DependencyIdentity>> {
    let selector = IdentitySelector { name, manifest, version };
    let anywhere = IdentitySelector { name, manifest: None, version };
    let used_in = manifest.and_then(|wanted| {
        inventory.manifests.iter().zip(0_u32..).find(|(path, _)| *path == wanted)
    });
    let mut nodes: Vec<_> = inventory
        .nodes
        .into_iter()
        .filter(|node| anywhere.selects(&node.identity, Some(node.resolved_version.as_str())))
        .filter(|node| {
            manifest.is_none() || used_in.is_some_and(|(_, index)| node.used_in.contains(&index))
        })
        .collect();
    let own = |node: &DependencyNode| manifest == Some(node.manifest.as_str());
    if nodes.iter().any(own) {
        nodes.retain(own);
    } else if manifest.is_some() {
        let mut seen = HashSet::new();
        nodes.retain(|node| {
            let package = (node.identity.name.clone(), node.identity.source);
            seen.insert((node.lockfile.clone(), package, node.resolved_version.clone()))
        });
    }
    let mut matches: Vec<DependencyIdentity> = nodes
        .into_iter()
        .map(|node| DependencyIdentity { version: Some(node.resolved_version), ..node.identity })
        .collect();
    if matches.is_empty() {
        matches = selector.direct(direct);
    }
    let mut identities: Vec<DependencyIdentity> = Vec::new();
    for identity in matches {
        if !identities.contains(&identity) {
            identities.push(identity);
        }
    }
    if identities.is_empty() {
        return Err(not_found(incomplete));
    }
    let versions: BTreeSet<_> = identities.iter().map(|identity| &identity.version).collect();
    if versions.len() > MAX_EXPLAINED_VERSIONS {
        return Err(invalid(DEPENDENCY_AMBIGUOUS));
    }
    Ok(identities)
}

pub fn resolve_identity(
    direct: Vec<DependencyInsight>,
    nodes: Vec<DependencyNode>,
    name: &str,
    manifest: Option<&str>,
    version: Option<&str>,
    incomplete: Option<DependencyReadLimit>,
) -> Result<DependencyIdentity> {
    let selector = IdentitySelector { name, manifest, version };
    let mut matches = selector.direct(direct);
    if matches.is_empty() {
        matches = selector.locked(nodes);
    }
    let identity = matches.pop().ok_or_else(|| not_found(incomplete))?;
    if matches.iter().any(|other| *other != identity) {
        return Err(invalid(DEPENDENCY_AMBIGUOUS));
    }
    Ok(identity)
}

fn not_found(incomplete: Option<DependencyReadLimit>) -> Error {
    match incomplete {
        Some(_) => revision::invalid(INCOMPLETE_TREE),
        None => invalid(DEPENDENCY_NOT_FOUND),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDetail {
    pub path: String,
    pub insights: Vec<DependencyInsight>,
    pub comparison: DependencyComparison,
    pub corpus: shared_types::AdvisoryCorpusStatus,
    pub license_concerns: Vec<PackageLicenseConcern>,
    pub license_failure: Option<String>,
}

pub fn online_scan_available(settings: &DependencyInsightSettings) -> bool {
    settings.network_mode.is_online()
}

pub fn summarize_file<'a>(
    path: &str,
    head: impl IntoIterator<Item = &'a DependencyInsight>,
) -> DependencyFileSummary {
    let own: Vec<&DependencyInsight> =
        head.into_iter().filter(|insight| belongs_to_file(insight, path)).collect();
    DependencyFileSummary {
        path: path.to_owned(),
        status: STATUS_PRIORITY
            .into_iter()
            .find(|status| own.iter().any(|insight| insight.status == *status)),
        freshness: own.iter().fold(AdvisoryFreshness::Fresh, |worst, insight| {
            worst.max(insight.provenance.freshness)
        }),
        dependencies: own.len(),
        advisories: own.iter().map(|insight| insight.findings.len()).sum(),
    }
}

pub fn diff_scope(
    head_revision: &str,
    base_revision: Option<&str>,
    settings: &DependencyInsightSettings,
) -> DependencyAnalysisScope {
    DependencyAnalysisScope {
        selection_id: DIFF_SELECTION_ID.to_owned(),
        generation: DIFF_GENERATION,
        head_revision: head_revision.to_owned(),
        base_revision: base_revision.map(str::to_owned),
        ecosystems: settings.enabled_ecosystems.clone(),
    }
}

pub async fn diff_summary<R, F>(
    read: &R,
    repository: &Path,
    head_revision: &str,
    paths: &[String],
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<DependencyDiffSummary>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let scope = diff_scope(head_revision, None, settings);
    let (head, notices, incomplete, unavailable) =
        match routed_read(read, repository, &scope, directory, settings).await {
            Ok(routed) => (routed.head, routed.notices, routed.incomplete, None),
            Err(Error::RevisionNotFound { .. }) => {
                (Vec::new(), Vec::new(), None, Some(DependencyUnavailable::Revision))
            }
            Err(error) => return Err(error),
        };
    let offline = !online_scan_available(settings);
    let documents = match unavailable {
        Some(_) => BTreeMap::new(),
        None => license_documents(read, head_revision, is_license_source).await?,
    };
    let read = SummaryRead { head, notices, incomplete, unavailable, offline, documents };
    summarize(paths, read).await
}

pub async fn period_summary<R, F>(
    read: &R,
    repository: &Path,
    period: RangeInclusive<i64>,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<Option<DependencyDiffSummary>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let root = repository
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repository.to_path_buf() })?
        .to_owned();
    let (from, through) = period.into_inner();
    let bounds = run_blocking(PERIOD_OPERATION, move || {
        workspace_runtime::jujutsu::with_own_head(Path::new(&root), || {
            engine_git::period_bounds(&root, from, through)
        })
    })
    .await?;
    let Some(engine_git::PeriodBounds { head, base }) = bounds else {
        return Ok(None);
    };
    let new_sha = head.clone();
    let target = match base {
        Some(old_sha) => DiffTarget::TreeToTree { old_sha, new_sha },
        None => DiffTarget::EmptyTreeToTree { new_sha },
    };
    let files =
        read(ReadOperation::DiffFiles { target, tracked_only: false }).await?.into_diff_files()?;
    let mut paths: Vec<String> = files
        .into_iter()
        .filter_map(|file| file.new_path.or(file.old_path))
        .filter(|path| is_dependency_source(path))
        .collect();
    if paths.is_empty() {
        return Ok(None);
    }
    paths.sort_unstable();
    diff_summary(read, repository, &head, &paths, directory, settings).await.map(Some)
}

pub async fn working_tree_summary(
    worktree: &Path,
    paths: &[String],
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<DependencyDiffSummary> {
    let (worktree, wanted) = (worktree.to_path_buf(), paths.to_vec());
    let ecosystems = settings.enabled_ecosystems.clone();
    let (documents, incomplete) =
        run_blocking(WORKING_OPERATION, move || working_documents(&worktree, &wanted, &ecosystems))
            .await?;
    let (directory, owned) = (directory.to_path_buf(), settings.clone());
    let (head, notices, documents) = run_blocking(WORKING_OPERATION, move || {
        let (rows, notices) = revision::analyze(&documents, &owned.enabled_ecosystems)?;
        let (_, head) = match_read_pair(&directory, &owned, &[], &rows)?;
        let mut documents = documents;
        documents.retain(|path, _| is_license_source(path));
        Ok((head, notices, documents))
    })
    .await?;
    let offline = !online_scan_available(settings);
    let read = SummaryRead { head, notices, incomplete, unavailable: None, offline, documents };
    summarize(paths, read).await
}

type WorkingDocuments = (BTreeMap<String, Vec<u8>>, Option<DependencyReadLimit>);

fn working_documents(
    worktree: &Path,
    paths: &[String],
    ecosystems: &[Ecosystem],
) -> Result<WorkingDocuments> {
    let root = worktree
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: worktree.to_path_buf() })?;
    let searched = |path: &String| {
        path.rsplit('/').next().is_some_and(|name| {
            ecosystems.iter().any(|ecosystem| revision::is_document_of(*ecosystem, name))
        })
    };
    let mut wanted: BTreeSet<String> =
        paths.iter().flat_map(|path| origin_documents(path)).filter(searched).collect();
    wanted.extend(license_sources().map(str::to_owned));
    let mut incomplete = None;
    let base = workspace_runtime::jujutsu::with_own_head(worktree, || {
        engine_git::resolve_revision(root, WORKING_BASE_REVISION)
    });
    match base {
        Ok(oid) => {
            let source = RevisionBlobSource::open(root)?;
            let (listing, cut) = list_documents(&source.revision(&oid)?, ecosystems)?;
            if cut == Some(DependencyReadLimit::TreeListing) {
                return Err(revision::invalid(INCOMPLETE_TREE));
            }
            incomplete = cut;
            wanted.extend(listing.paths);
        }
        Err(Error::RevisionNotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    let mut documents = BTreeMap::new();
    for path in wanted {
        match engine_git::read_working_file(root, &path)? {
            WorkingFileRead::Editable { content, .. } => {
                documents.insert(path, content.into_bytes());
            }
            WorkingFileRead::Unavailable {
                reason: WorkingFileUnavailable::Missing | WorkingFileUnavailable::NotRegularFile,
                ..
            } => {}
            WorkingFileRead::Unavailable { .. } if !searched(&path) => {}
            WorkingFileRead::Unavailable { .. } if !notice_blocks(&path) => {
                documents.insert(path, UNREADABLE_DEPENDENCY_DOCUMENT.to_vec());
            }
            WorkingFileRead::Unavailable { reason: WorkingFileUnavailable::TooLarge, .. } => {
                return Err(revision::invalid(DOCUMENT_LIMIT));
            }
            WorkingFileRead::Unavailable { path, reason } => {
                return Err(Error::WorkingFile {
                    operation: WORKING_OPERATION,
                    path,
                    detail: format!("{reason:?}"),
                });
            }
        }
    }
    Ok((documents, incomplete))
}

struct SummaryRead {
    head: Vec<DependencyInsight>,
    notices: Vec<DependencyNotice>,
    incomplete: Option<DependencyReadLimit>,
    unavailable: Option<DependencyUnavailable>,
    offline: bool,
    documents: BTreeMap<String, Vec<u8>>,
}

fn judged_rows(
    rows: &[DependencyInsight],
    documents: &BTreeMap<String, Vec<u8>>,
) -> (Vec<PackageLicenseConcern>, Option<Error>) {
    let packages = rows.iter().filter_map(|row| {
        let version = row.resolved.as_ref()?.version.as_str();
        Some((&row.identity, version, row.releases.license.as_deref()))
    });
    package_concerns(packages, documents)
}

async fn summarize(paths: &[String], read: SummaryRead) -> Result<DependencyDiffSummary> {
    let SummaryRead { head, notices, incomplete, unavailable, offline, documents } = read;
    let files = paths.iter().map(|path| summarize_file(path, &head)).collect();
    let mut insights: Vec<_> = head
        .into_iter()
        .filter(|insight| paths.iter().any(|path| belongs_to_file(insight, path)))
        .collect();
    let (insights, unlicensed) = run_blocking(LOCAL_OPERATION, move || {
        let notice = local_insight_licenses(&mut insights, &|| Ok(()))?;
        Ok((insights, notice))
    })
    .await?;
    let mut notices = notices;
    notices.extend(unlicensed.filter(|notice| !notices.contains(notice)));
    let (license_concerns, failure) = judged_rows(&insights, &documents);
    notices.extend(
        failure.map(|error| DependencyNotice::UnreadableLicenseRules { detail: error.to_string() }),
    );
    Ok(DependencyDiffSummary {
        license_concerns,
        notices,
        incomplete,
        unavailable,
        offline,
        changes: Vec::new(),
        files,
        insights,
    })
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: LOCAL_OPERATION.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

pub(crate) fn now_millis() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| invalid(&error.to_string()))?;
    i64::try_from(elapsed.as_millis()).map_err(|error| invalid(&error.to_string()))
}

pub fn unavailable(reason: DependencyUnavailable, repository: &Path, revision: &str) -> Error {
    match reason {
        DependencyUnavailable::Path | DependencyUnavailable::Repository => {
            Error::RepositoryPathUnavailable { path: repository.to_path_buf() }
        }
        DependencyUnavailable::Revision => {
            Error::RevisionNotFound { revision: revision.to_owned() }
        }
    }
}

async fn revision_read<R, F>(
    read: &R,
    repository: &Path,
    revision: &str,
    ecosystems: &[Ecosystem],
) -> Result<DependencyInventoryRead>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let typed = DependencyRevision::try_new(revision.to_owned())?;
    match fetch_dependency_inventory(read, typed, ecosystems.to_vec(), true).await? {
        DependencyInventoryOutcome::Ready(read) => Ok(read),
        DependencyInventoryOutcome::Unavailable { reason } => {
            Err(unavailable(reason, repository, revision))
        }
    }
}

pub struct RoutedRead {
    pub base: Vec<DependencyInsight>,
    pub base_inventory: Option<DependencyInventory>,
    pub head: Vec<DependencyInsight>,
    pub inventory: DependencyInventory,
    pub incomplete: Option<DependencyReadLimit>,
    pub notices: Vec<DependencyNotice>,
}

pub fn require_complete(incomplete: Option<DependencyReadLimit>) -> Result<()> {
    match incomplete {
        Some(DependencyReadLimit::TreeListing) => Err(revision::invalid(INCOMPLETE_TREE)),
        Some(DependencyReadLimit::Documents) => Err(revision::invalid(DOCUMENT_LIMIT)),
        Some(
            DependencyReadLimit::SbomListing
            | DependencyReadLimit::IncludedFiles
            | DependencyReadLimit::PackageListing,
        )
        | None => Ok(()),
    }
}

pub fn require_listed(incomplete: Option<DependencyReadLimit>, wanted: Ecosystem) -> Result<()> {
    let cut = match incomplete {
        Some(DependencyReadLimit::PackageListing) => {
            !matches!(wanted, Ecosystem::Npm | Ecosystem::CratesIo)
        }
        Some(DependencyReadLimit::IncludedFiles) => wanted == Ecosystem::PyPi,
        Some(
            DependencyReadLimit::SbomListing
            | DependencyReadLimit::Documents
            | DependencyReadLimit::TreeListing,
        )
        | None => false,
    };
    if cut {
        return Err(revision::invalid(INCOMPLETE_TREE));
    }
    Ok(())
}

pub fn require_readable(notices: &[DependencyNotice]) -> Result<()> {
    let unreadable = notices.iter().find_map(|notice| match notice {
        DependencyNotice::UnreadableManifest { manifest, detail } => {
            notice_blocks(manifest).then_some((manifest, detail))
        }
        DependencyNotice::AmbiguousLockfiles { .. }
        | DependencyNotice::UnreadableLockfile { .. }
        | DependencyNotice::UnreadableLicenses { .. }
        | DependencyNotice::UnreadableLicenseRules { .. } => None,
    });
    match unreadable {
        Some((manifest, detail)) => Err(revision::invalid_at(manifest, detail)),
        None => Ok(()),
    }
}

pub async fn routed_read<R, F>(
    read: &R,
    repository: &Path,
    scope: &DependencyAnalysisScope,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<RoutedRead>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    validate_analysis_settings(scope, settings)?;
    let generation = begin_request(scope)?;
    let (head, base) = futures_util::future::join(
        revision_read(read, repository, &scope.head_revision, &scope.ecosystems),
        async {
            match &scope.base_revision {
                Some(revision) => {
                    revision_read(read, repository, revision, &scope.ecosystems).await.map(Some)
                }
                None => Ok(None),
            }
        },
    )
    .await;
    let (head, base) = (head?, base?);
    requests().checkpoint(&generation)?;
    let (base_inventory, base_rows, base_incomplete, base_notices) = match base {
        Some(read) => (Some(read.inventory), read.direct, read.incomplete, read.notices),
        None => (None, Vec::new(), None, Vec::new()),
    };
    let incomplete = head.incomplete.max(base_incomplete);
    let (directory, settings) = (directory.to_path_buf(), settings.clone());
    let DependencyInventoryRead { inventory, direct, mut notices, .. } = head;
    notices.extend(base_notices);
    let (base, head) = tokio::task::spawn_blocking(move || {
        match_read_pair(&directory, &settings, &base_rows, &direct)
    })
    .await
    .map_err(|error| invalid(&format!("{MATCH_WORKER}: {error}")))??;
    requests().checkpoint(&generation)?;
    Ok(RoutedRead { base, base_inventory, head, inventory, incomplete, notices })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyCompareOutcome {
    Ready(Box<DependencyInventoryDiff>),
    Unavailable(DependencyUnavailable),
}

pub struct InventoryDetailRequest<'a> {
    pub repository: &'a Path,
    pub directory: &'a Path,
    pub manifest: &'a str,
    pub head: String,
    pub base: Option<String>,
    pub scan: bool,
    pub loaded: Option<LoadedRows>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedRows {
    pub revision: String,
    pub ecosystems: Vec<Ecosystem>,
    pub direct: Arc<[DependencyInsight]>,
    pub incomplete: Option<DependencyReadLimit>,
    pub notices: Arc<[DependencyNotice]>,
}

impl From<DependencyInventoryRead> for LoadedRows {
    fn from(read: DependencyInventoryRead) -> Self {
        Self {
            revision: read.inventory.revision_oid,
            ecosystems: read.inventory.ecosystems,
            direct: Arc::from(read.direct),
            incomplete: read.incomplete,
            notices: Arc::from(read.notices),
        }
    }
}

pub async fn listed_inventory<R, F>(
    read: &R,
    state: &Arc<store::SqlStore>,
    revision: String,
) -> Result<MatchedInventory>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let settings = settings_blocking(state).await?;
    list_revision(read, &settings, revision, (true, false)).await
}

pub async fn stored_inventory(
    state: &Arc<store::SqlStore>,
    directory: &Path,
    cache: Arc<store::engine::Engine>,
    path: PathBuf,
    revision: String,
) -> Result<Option<MatchedInventory>> {
    let settings = settings_blocking(state).await?;
    let ecosystems = settings.enabled_ecosystems.clone();
    let stored = run_blocking(INVENTORY_OPERATION, move || {
        read_stored_inventory(&path.to_string_lossy(), &revision, &ecosystems, &cache)
    })
    .await?;
    let Some(read) = stored else { return Ok(None) };
    let listed = MatchedInventory {
        transitive: transitive_rows(&read.inventory.nodes)?,
        outcome: DependencyInventoryOutcome::Ready(read),
    };
    match_listed(directory, &settings, listed).await.map(Some)
}

pub async fn matched_inventory<R, F>(
    read: &R,
    state: &Arc<store::SqlStore>,
    directory: &Path,
    mut listed: MatchedInventory,
) -> Result<MatchedInventory>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let settings = settings_blocking(state).await?;
    if let DependencyInventoryOutcome::Ready(shown) = &listed.outcome
        && shown.inventory.nodes.iter().any(awaits_installed_license)
    {
        let revision = DependencyRevision::try_new(shown.inventory.revision_oid.clone())?;
        let ecosystems = settings.enabled_ecosystems.clone();
        listed.outcome = fetch_dependency_inventory(read, revision, ecosystems, true).await?;
    }
    match_listed(directory, &settings, listed).await
}

async fn settings_blocking(state: &Arc<store::SqlStore>) -> Result<DependencyInsightSettings> {
    let state = Arc::clone(state);
    run_blocking(INVENTORY_OPERATION, move || configured_settings(&state)).await
}

async fn judge_licenses<R, F>(
    read: &R,
    base: &DependencyInventory,
    head: &DependencyInventory,
    diff: &mut DependencyInventoryDiff,
) where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let documents = async {
        Ok::<_, Error>(LicenseDocuments {
            base: license_documents(read, &base.revision_oid, is_license_rule).await?,
            head: license_documents(read, &head.revision_oid, is_license_source).await?,
        })
    }
    .await;
    annotate_licenses(diff, base, head, documents);
}

pub async fn judge_release_licenses<R, F>(read: &R, revision: &str, fetch: &mut ReleaseFetch)
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let ReleaseFetch::Fetched(fetched) = fetch else { return };
    if fetched.rows.iter().all(|row| row.license.is_none()) {
        return;
    }
    let documents = license_documents(read, revision, is_license_source).await;
    let packages = fetched.rows.iter().filter_map(|row| {
        Some((&row.identity, row.resolved_version.as_str(), Some(row.license.as_deref()?)))
    });
    fetched.license_concerns = match documents {
        Ok(documents) => package_concerns(packages, &documents).0,
        Err(error) => {
            fetched.policy_failure.get_or_insert(error);
            packages
                .map(|(identity, version, _)| PackageLicenseConcern {
                    identity: identity.clone(),
                    version: version.to_owned(),
                    concern: LicenseConcern::RulesUnread,
                })
                .collect()
        }
    };
}

fn fill_cached_licenses(
    releases: &Snapshot,
    sides: [(&mut DependencyInventory, &[DependencyInsight]); 2],
) -> Result<Option<Error>> {
    let mut unread = None;
    let now = u64::try_from(now_millis()? / 1000).map_err(|error| invalid(&error.to_string()))?;
    for (inventory, direct) in sides {
        let transitive = transitive_rows(&inventory.nodes)?;
        let mut declared: HashMap<(&DependencyIdentity, &str), Vec<&str>> = HashMap::new();
        for row in direct.iter().chain(&transitive) {
            if let Some(resolved) = &row.resolved {
                let listed = declared.entry((&row.identity, resolved.version.as_str()));
                listed.or_default().push(&row.declared.raw);
            }
        }
        let unlicensed = inventory.nodes.iter_mut().filter(|node| {
            node.license.is_none() && node.identity.source == PackageSource::Registry
        });
        for node in unlicensed {
            let ecosystem = node.identity.ecosystem;
            let timed = (ecosystem == Ecosystem::Npm)
                .then_some(shared_types::dependency_insights::NPM_RELEASE_TIMES_CACHE_KEY);
            let (name, version) = (node.identity.name.as_str(), node.resolved_version.as_str());
            let listed = declared.get(&(&node.identity, version));
            let rows = listed.into_iter().flatten().flat_map(|raw| {
                let kinds = [Some(ecosystem.name()), timed].into_iter().flatten();
                kinds.map(move |kind| [kind, name, *raw, version])
            });
            for key in rows.chain([installed_license_key(&node.identity, version)]) {
                let age = RELEASE_CACHE_MAX_AGE_SECONDS;
                match store::get_registry_release_cache(releases, &key, now, age) {
                    Ok(cached) => {
                        let held = cached.and_then(|releases| releases.license);
                        node.license = node.license.take().or(held);
                    }
                    Err(error) => {
                        unread.get_or_insert(error);
                    }
                }
            }
        }
    }
    Ok(unread)
}

fn installed_license_key<'a>(identity: &'a DependencyIdentity, version: &'a str) -> ReleaseKey<'a> {
    [INSTALLED_LICENSE_CACHE_KEY, identity.ecosystem.name(), &identity.name, version]
}

fn names_installed_license(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
) -> bool {
    online_scan_available(settings)
        && matches!(identity.ecosystem, Ecosystem::PyPi | Ecosystem::Maven)
        && identity.source == PackageSource::Registry
        && identity.has_release_source()
        && settings.enabled_ecosystems.contains(&identity.ecosystem)
}

async fn lookup_license(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
    version: &str,
    cache: Option<&Engine>,
    registry: &dyn providers::release::ReleaseTransport,
) -> Result<Option<String>> {
    if !names_installed_license(settings, identity) {
        return Ok(None);
    }
    let now = u64::try_from(now_millis()? / 1000).map_err(|error| invalid(&error.to_string()))?;
    let key = installed_license_key(identity, version);
    if let Some(cache) = cache {
        let age = RELEASE_CACHE_MAX_AGE_SECONDS;
        if let Some(held) = store::get_registry_release_cache(&cache.snapshot()?, &key, now, age)? {
            return Ok(held.license);
        }
    }
    let found =
        providers::release::lookup_installed_license(settings, identity, version, registry).await?;
    if let Some(cache) = cache {
        store::put_registry_release_cache(cache, &key, now, &found)?;
    }
    Ok(found.license)
}

fn changed_licenses(
    settings: &DependencyInsightSettings,
    base: &DependencyInventory,
    head: &DependencyInventory,
) -> HashSet<(DependencyIdentity, String)> {
    fn held(node: &DependencyNode) -> (Ecosystem, &str, &str) {
        (node.identity.ecosystem, &node.identity.name, &node.resolved_version)
    }
    let before: HashSet<_> = base.nodes.iter().map(held).collect();
    let after: HashSet<_> = head.nodes.iter().map(held).collect();
    let named: HashSet<_> = after.iter().map(|(ecosystem, name, _)| (*ecosystem, *name)).collect();
    let added = head.nodes.iter().filter(|node| !before.contains(&held(node)));
    let replaced = base.nodes.iter().filter(|node| {
        !after.contains(&held(node))
            && named.contains(&(node.identity.ecosystem, node.identity.name.as_str()))
    });
    added
        .chain(replaced)
        .filter(|node| node.license.is_none() && names_installed_license(settings, &node.identity))
        .map(|node| (node.identity.clone(), node.resolved_version.clone()))
        .take(MAX_ONLINE_SCAN_ROWS)
        .collect()
}

async fn settle_license<'a>(
    settings: &'a DependencyInsightSettings,
    identity: DependencyIdentity,
    version: String,
    cache: &'a Engine,
    registry: &'a dyn providers::release::ReleaseTransport,
) -> (DependencyIdentity, String, Result<Option<String>>) {
    let found = lookup_license(settings, &identity, &version, Some(cache), registry).await;
    (identity, version, found)
}

async fn fill_changed_licenses(
    settings: &DependencyInsightSettings,
    cache: &Engine,
    registry: &dyn providers::release::ReleaseTransport,
    base: &mut DependencyInventory,
    head: &mut DependencyInventory,
) -> Option<Error> {
    let mut queued = changed_licenses(settings, base, head).into_iter();
    let mut running = FuturesUnordered::new();
    let mut failure = None;
    loop {
        while running.len() < RELEASE_LOOKUP_CONCURRENCY {
            let Some((identity, version)) = queued.next() else {
                break;
            };
            running.push(settle_license(settings, identity, version, cache, registry));
        }
        let Some((identity, version, found)) = running.next().await else {
            break;
        };
        match found {
            Ok(license) => {
                for node in base.nodes.iter_mut().chain(&mut head.nodes) {
                    if node.identity == identity && node.resolved_version == version {
                        node.license.clone_from(&license);
                    }
                }
            }
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure
}

pub struct InstalledLicense {
    pub license: String,
    pub concern: Option<LicenseConcern>,
}

pub async fn installed_license<R, F>(
    read: &R,
    state: &Arc<store::SqlStore>,
    cache: Option<&Engine>,
    head: &str,
    identity: &DependencyIdentity,
    version: &str,
    registry: &dyn providers::release::ReleaseTransport,
) -> Result<Option<InstalledLicense>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let settings = settings_blocking(state).await?;
    let Some(license) = lookup_license(&settings, identity, version, cache, registry).await? else {
        return Ok(None);
    };
    let documents = license_documents(read, head, is_license_source).await?;
    let packages = std::iter::once((identity, version, Some(license.as_str())));
    let concern = package_concerns(packages, &documents).0.pop().map(|known| known.concern);
    Ok(Some(InstalledLicense { license, concern }))
}

async fn license_documents<R, F>(
    read: &R,
    revision: &str,
    wanted: fn(&str) -> bool,
) -> Result<BTreeMap<String, Vec<u8>>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let root =
        ReadOperation::ListTree { revision: revision.to_owned(), path: None, recursive: false };
    let mut documents = BTreeMap::new();
    for entry in read(root).await?.into_list_tree()? {
        if !entry.mode.starts_with(REGULAR_FILE_MODE) || !wanted(&entry.path) {
            continue;
        }
        let file = ReadOperation::FileAtRevision {
            path: entry.path.clone(),
            revision: revision.to_owned(),
        };
        documents.insert(entry.path, read(file).await?.into_file_at_revision()?);
    }
    Ok(documents)
}

async fn matched_with<R, F>(
    read: &R,
    directory: &Path,
    settings: &DependencyInsightSettings,
    revision: String,
) -> Result<DependencyInventoryOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    Ok(match_revision(read, directory, settings, revision, false).await?.outcome)
}

async fn match_revision<R, F>(
    read: &R,
    directory: &Path,
    settings: &DependencyInsightSettings,
    revision: String,
    with_transitive: bool,
) -> Result<MatchedInventory>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let listed = list_revision(read, settings, revision, (with_transitive, true)).await?;
    match_listed(directory, settings, listed).await
}

async fn list_revision<R, F>(
    read: &R,
    settings: &DependencyInsightSettings,
    revision: String,
    (with_transitive, installed): (bool, bool),
) -> Result<MatchedInventory>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let typed = DependencyRevision::try_new(revision)?;
    let ecosystems = settings.enabled_ecosystems.clone();
    let outcome = fetch_dependency_inventory(read, typed, ecosystems, installed).await?;
    let transitive = match &outcome {
        DependencyInventoryOutcome::Ready(inventory) if with_transitive => {
            transitive_rows(&inventory.inventory.nodes)?
        }
        _ => Vec::new(),
    };
    Ok(MatchedInventory { outcome, transitive })
}

async fn match_listed(
    directory: &Path,
    settings: &DependencyInsightSettings,
    listed: MatchedInventory,
) -> Result<MatchedInventory> {
    let MatchedInventory { outcome, transitive } = listed;
    let DependencyInventoryOutcome::Ready(mut inventory) = outcome else {
        return Ok(MatchedInventory { outcome, transitive });
    };
    let (matchable, rejected): (Vec<_>, Vec<_>) =
        transitive.into_iter().partition(dependency_insights::matcher::is_matchable);
    let (directory, settings) = (directory.to_path_buf(), settings.clone());
    let direct = std::mem::take(&mut inventory.direct);
    let (mut transitive, matched) = run_blocking(INVENTORY_OPERATION, move || {
        match_read_pair(&directory, &settings, &matchable, &direct)
    })
    .await?;
    transitive.extend(rejected);
    inventory.direct = matched;
    Ok(MatchedInventory { outcome: DependencyInventoryOutcome::Ready(inventory), transitive })
}

fn transitive_rows(nodes: &[DependencyNode]) -> Result<Vec<DependencyInsight>> {
    nodes
        .iter()
        .filter(|node| node.relation != DependencyRelation::Direct)
        .map(transitive_insight)
        .collect()
}

fn transitive_insight(node: &DependencyNode) -> Result<DependencyInsight> {
    let lockfile_path = node.lockfile.clone().ok_or_else(|| Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestParseFailed {
            manifest: node.manifest.clone(),
            detail: TRANSITIVE_LOCKFILE_MISSING.to_owned(),
        },
    })?;
    let mut row = DependencyInsight {
        identity: node.identity.clone(),
        declared: DeclaredConstraint {
            raw: node.resolved_version.clone(),
            span: None,
            kind: ConstraintKind::Exact,
            section: None,
        },
        resolved: None,
        resolution_state: ResolutionState::Unresolved,
        unsupported_reason: Some(DependencyUnsupportedReason::TransitiveVersionNotSemver),
        failure_reason: None,
        findings: Vec::new(),
        releases: ReleaseAvailability::default(),
        provenance: AdvisoryProvenance::default(),
        status: DependencyInsightStatus::Unsupported,
    };
    if node.identity.ecosystem.version(&node.resolved_version).is_some() {
        row.resolved = Some(ResolvedVersion {
            version: node.resolved_version.clone(),
            span: None,
            lockfile_path,
        });
        row.resolution_state = ResolutionState::Resolved;
        row.unsupported_reason = (row.identity.ecosystem == Ecosystem::Npm
            && row.identity.source == PackageSource::Unsupported)
            .then_some(DependencyUnsupportedReason::RegistryNotDeclared);
        row.status = DependencyInsightStatus::Unknown;
    }
    Ok(row)
}

#[derive(Debug, Clone)]
pub struct MatchedInventory {
    pub outcome: DependencyInventoryOutcome,
    pub transitive: Vec<DependencyInsight>,
}

pub async fn matched_dependency_tree<R, F>(
    read: &R,
    repository: &Path,
    directory: &Path,
    settings: &DependencyInsightSettings,
    revision: String,
    manifest: String,
) -> Result<DependencyTreeView>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let matched = match_revision(read, directory, settings, revision.clone(), true).await?;
    let inventory = match matched.outcome {
        DependencyInventoryOutcome::Ready(inventory) => inventory,
        DependencyInventoryOutcome::Unavailable { reason } => {
            return Err(unavailable(reason, repository, &revision));
        }
    };
    let pinned = DependencyRevision::try_new(inventory.inventory.revision_oid)?;
    let mut tree = fetch_dependency_tree(read, pinned, manifest).await?;
    let mut checked = HashMap::new();
    for row in inventory.direct.iter().chain(&matched.transitive) {
        let resolved = row.resolved.as_ref().map(|resolved| resolved.version.as_str());
        let advisories = row.findings.iter().filter(|finding| !finding.withdrawn).count();
        checked.insert(
            (&row.identity, resolved.or(row.identity.version.as_deref())),
            (row.status, u32::try_from(advisories).map_err(|error| invalid(&error.to_string()))?),
        );
    }
    for node in &mut tree.nodes {
        if !settings.enabled_ecosystems.contains(&node.identity.ecosystem) {
            continue;
        }
        let found = checked.get(&(&node.identity, known_version(&node.version))).copied();
        (node.status, node.advisory_count) = found.ok_or_else(|| Error::DependencyInsights {
            reason: DependencyInsightsRejection::InventoryIdentityMissing {
                package: node.identity.name.clone(),
            },
        })?;
    }
    Ok(tree)
}

pub async fn compare_inventories<R, F>(
    read: &R,
    state: &Arc<store::SqlStore>,
    directory: &Path,
    cache: Option<Arc<Engine>>,
    base: String,
    head: String,
    registry: &dyn providers::release::ReleaseTransport,
) -> Result<DependencyCompareOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let settings = settings_blocking(state).await?;
    let (base, head) = futures_util::future::join(
        matched_with(read, directory, &settings, base),
        matched_with(read, directory, &settings, head),
    )
    .await;
    match (base?, head?) {
        (
            DependencyInventoryOutcome::Ready(mut base),
            DependencyInventoryOutcome::Ready(mut head),
        ) => {
            require_readable(&base.notices)?;
            require_readable(&head.notices)?;
            withhold_unread(&mut base.direct, |row| &row.identity, &head.direct, &head.notices);
            let nodes = &mut base.inventory.nodes;
            withhold_unread(nodes, |node| &node.identity, &head.direct, &head.notices);
            let mut unread = None;
            if let Some(cache) = cache.filter(|_| online_scan_available(&settings)) {
                let sides = [
                    (&mut base.inventory, base.direct.as_slice()),
                    (&mut head.inventory, head.direct.as_slice()),
                ];
                if let Some(error) = fill_cached_licenses(&cache.snapshot()?, sides)? {
                    tracing::warn!(%error, "cached licences skipped");
                }
                let (before, after) = (&mut base.inventory, &mut head.inventory);
                unread = fill_changed_licenses(&settings, &cache, registry, before, after).await;
            }
            let incomplete = base.incomplete.or(head.incomplete);
            let mut diff = diff_inventories(
                (&base.inventory, &base.direct),
                (&head.inventory, &head.direct),
                incomplete,
            )?;
            judge_licenses(read, &base.inventory, &head.inventory, &mut diff).await;
            diff.licenses_unread = diff.licenses_unread.or(unread.map(|error| error.to_string()));
            Ok(DependencyCompareOutcome::Ready(Box::new(diff)))
        }
        (DependencyInventoryOutcome::Unavailable { reason }, _)
        | (_, DependencyInventoryOutcome::Unavailable { reason }) => {
            Ok(DependencyCompareOutcome::Unavailable(reason))
        }
    }
}

pub async fn inventory_detail<R, F>(
    read: &R,
    state: &Arc<store::SqlStore>,
    request: InventoryDetailRequest<'_>,
) -> Result<DependencyDetail>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let settings = settings_blocking(state).await?;
    let InventoryDetailRequest { repository, directory, manifest, head, base, scan, loaded } =
        request;
    let scope = diff_scope(&head, base.as_deref(), &settings);
    let settings_ref = &settings;
    let rows = move |revision: String| async move {
        match matched_with(read, directory, settings_ref, revision.clone()).await? {
            DependencyInventoryOutcome::Ready(inventory) => Ok(LoadedRows::from(inventory)),
            DependencyInventoryOutcome::Unavailable { reason } => {
                Err(unavailable(reason, repository, &revision))
            }
        }
    };
    let enabled: BTreeSet<Ecosystem> = settings.enabled_ecosystems.iter().copied().collect();
    let head_rows = match loaded {
        Some(loaded)
            if loaded.revision == head
                && loaded.ecosystems.iter().copied().collect::<BTreeSet<_>>() == enabled =>
        {
            loaded
        }
        _ => rows(head.clone()).await?,
    };
    let documents = license_documents(read, &head, is_license_source).await?;
    require_readable(&head_rows.notices)?;
    let (base_rows, incomplete) = match base {
        Some(base) => {
            let base_rows = rows(base).await?;
            require_readable(&base_rows.notices)?;
            let incomplete = base_rows.incomplete.max(head_rows.incomplete);
            (base_rows.direct, incomplete)
        }
        None => (Arc::from([]), head_rows.incomplete),
    };
    let notices = Arc::clone(&head_rows.notices);
    let head_rows = if scan {
        require_online(&settings)?;
        let path = workspace_runtime::repository_settings::identity(repository)?;
        let policies =
            crate::dependency_policy::read(state, &engine_git::repository_identity(path)?)?;
        let head = &head_rows.direct;
        let visible: Vec<_> = head
            .iter()
            .filter(|row| belongs_to_file(row, manifest))
            .filter(|row| row.identity.has_release_source())
            .filter(|row| !unchanged_in(&base_rows, row))
            .map(selector_of)
            .filter(|candidate| head.iter().filter(|row| candidate.matches(row)).count() == 1)
            .take(MAX_ONLINE_SCAN_ROWS)
            .collect();
        let timed = policies.cooldown.days_for(Ecosystem::Npm) > 0;
        Arc::from(
            scan_prepared(scope, head_rows.direct.to_vec(), &visible, &settings, state, timed)
                .await?
                .insights,
        )
    } else {
        head_rows.direct
    };
    let manifest = manifest.to_owned();
    let directory = directory.to_path_buf();
    run_blocking(INVENTORY_OPERATION, move || {
        let insights = file_insights(&manifest, &head_rows);
        let mut base = base_rows.to_vec();
        withhold_unread(&mut base, |row| &row.identity, &head_rows, &notices);
        let (license_concerns, failure) = judged_rows(&insights, &documents);
        Ok(DependencyDetail {
            license_concerns,
            license_failure: failure.map(|error| error.to_string()),
            insights,
            comparison: compare_pair(&base, &head_rows, incomplete)?,
            corpus: corpus_status(&directory, &settings)?,
            path: manifest,
        })
    })
    .await
}

pub fn validate_analysis_settings(
    scope: &DependencyAnalysisScope,
    settings: &DependencyInsightSettings,
) -> Result<()> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    settings.validated()?;
    for ecosystem in &scope.ecosystems {
        settings.ecosystem_enabled(*ecosystem)?;
    }
    Ok(())
}

pub fn match_read_pair(
    directory: &Path,
    settings: &DependencyInsightSettings,
    base: &[DependencyInsight],
    head: &[DependencyInsight],
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>)> {
    let corpus =
        store::advisory::AdvisoryStore::open_with_budget(directory, settings.corpus_budget_bytes)?;
    dependency_insights::matcher::match_pair(&corpus, base, head, now_millis()?)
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

pub async fn compare<R, F>(
    read: &R,
    repository: &Path,
    scope: &DependencyAnalysisScope,
    directory: &Path,
    settings: &DependencyInsightSettings,
) -> Result<(DependencyInventoryDiff, Vec<DependencyNotice>)>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    if scope.base_revision.is_none() {
        return Err(invalid(BASE_REQUIRED));
    }
    let mut routed = routed_read(read, repository, scope, directory, settings).await?;
    require_readable(&routed.notices)?;
    withhold_unread(&mut routed.base, |row| &row.identity, &routed.head, &routed.notices);
    let Some(mut base_inventory) = routed.base_inventory else {
        return Err(invalid(BASE_REQUIRED));
    };
    let nodes = &mut base_inventory.nodes;
    withhold_unread(nodes, |node| &node.identity, &routed.head, &routed.notices);
    let mut unread = None;
    if online_scan_available(settings) {
        let sides = [
            (&mut base_inventory, routed.base.as_slice()),
            (&mut routed.inventory, routed.head.as_slice()),
        ];
        let filled =
            store::read_saved_releases(directory, |releases| fill_cached_licenses(releases, sides));
        unread = match filled {
            Ok(unread) => unread.flatten(),
            Err(error) => Some(error),
        };
    }
    let mut diff = diff_inventories(
        (&base_inventory, &routed.base),
        (&routed.inventory, &routed.head),
        routed.incomplete,
    )?;
    judge_licenses(read, &base_inventory, &routed.inventory, &mut diff).await;
    diff.licenses_unread = diff.licenses_unread.or(unread.map(|error| error.to_string()));
    routed.notices.retain(|notice| notice.skipped_file().is_some());
    Ok((diff, routed.notices))
}

pub fn compare_pair(
    base: &[DependencyInsight],
    head: &[DependencyInsight],
    incomplete: Option<DependencyReadLimit>,
) -> Result<DependencyComparison> {
    dependency_insights::compare::compare_dependencies_with(base, head, incomplete)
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
    settings.validated()?;
    if !settings.network_mode.is_online() {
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

pub async fn scan_prepared(
    scope: DependencyAnalysisScope,
    head: Vec<DependencyInsight>,
    visible: &[DependencyInsightSelector],
    settings: &DependencyInsightSettings,
    state: &store::SqlStore,
    include_release_times: bool,
) -> Result<DependencyInsightReport> {
    let transport = providers::release::RegistryReleaseTransport::new(
        providers::release::ReqwestReleaseHttp::new()?,
    );
    scan_rows(
        ScanRows { scope, head },
        visible,
        settings,
        &transport,
        include_release_times,
        || async { configured_settings(state) },
        || Ok(()),
    )
    .await
}

pub struct ScanRows {
    pub scope: DependencyAnalysisScope,
    pub head: Vec<DependencyInsight>,
}

pub async fn scan_rows<F, Fut, C, E>(
    rows: ScanRows,
    visible: &[DependencyInsightSelector],
    settings: &DependencyInsightSettings,
    transport: &dyn providers::release::ReleaseTransport,
    include_release_times: bool,
    load_settings: F,
    checkpoint: C,
) -> std::result::Result<DependencyInsightReport, E>
where
    F: Fn() -> Fut,
    Fut: Future<Output = std::result::Result<DependencyInsightSettings, E>>,
    C: Fn() -> std::result::Result<(), E>,
    E: From<Error>,
{
    let ScanRows { scope, mut head } = rows;
    require_online(settings)?;
    checkpoint()?;
    let selected = visible_online_rows(&head, visible)?;
    let mut releases = BTreeMap::new();
    for (index, row) in head.iter_mut().enumerate() {
        if !selected.contains(&index)
            || !row.identity.has_release_source()
            || transport.withholds(&row.identity)
        {
            continue;
        }
        checkpoint()?;
        let current = current_consent(&load_settings, row.identity.ecosystem).await?;
        let key = release_cache_key(row);
        let release = match releases.get(&key) {
            Some(release) => Clone::clone(release),
            None => {
                let release = providers::release::lookup_release(
                    &current,
                    &row.identity,
                    &row.declared.raw,
                    row.resolved.as_ref().map(|resolved| resolved.version.as_str()),
                    include_release_times,
                    transport,
                )
                .await?;
                checkpoint()?;
                releases.insert(key, release.clone());
                release
            }
        };
        row.releases = release;
    }
    require_online(&load_settings().await?)?;
    checkpoint()?;
    Ok(report(scope, head)?)
}

async fn current_consent<F, Fut, E>(
    load_settings: &F,
    ecosystem: Ecosystem,
) -> std::result::Result<DependencyInsightSettings, E>
where
    F: Fn() -> Fut,
    Fut: Future<Output = std::result::Result<DependencyInsightSettings, E>>,
    E: From<Error>,
{
    let current = load_settings().await?;
    require_online(&current)?;
    current.ecosystem_enabled(ecosystem)?;
    Ok(current)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyReleaseRow {
    pub identity: DependencyIdentity,
    pub resolved_version: String,
    pub latest: String,
    pub wanted: Option<String>,
    pub update: Option<UpdateKind>,
    pub status: ReleaseStatus,
    pub latest_release_day: Option<i64>,
    pub release_days: BTreeMap<String, i64>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseStatus {
    Evaluated { status: UpdateStatus, risk: RiskGroup },
    PolicyEvaluationFailed,
}

#[derive(Debug, Clone)]
pub struct FetchedReleases {
    pub rows: Vec<DependencyReleaseRow>,
    pub failed: BTreeMap<Ecosystem, usize>,
    pub first_failure: Option<Error>,
    pub no_stable_release: usize,
    pub unchecked: usize,
    pub uncached: Vec<DependencyInsight>,
    pub policy_failure: Option<Error>,
    pub license_concerns: Vec<PackageLicenseConcern>,
    pub today: i64,
    pub fetched_at_millis: i64,
}

#[derive(Debug, Clone)]
pub struct ReleaseScan {
    aggregate: FetchedReleases,
    pending: VecDeque<Vec<DependencyInsight>>,
    total: usize,
}

impl ReleaseScan {
    pub fn begin(mut aggregate: FetchedReleases) -> Self {
        let uncached = std::mem::take(&mut aggregate.uncached);
        let pending: VecDeque<_> =
            uncached.chunks(ONLINE_BATCH_ROWS).map(<[DependencyInsight]>::to_vec).collect();
        Self { total: pending.len(), aggregate, pending }
    }

    pub fn next_batch(&mut self) -> Option<Vec<DependencyInsight>> {
        self.pending.pop_front()
    }

    pub fn position(&self) -> (usize, usize) {
        (self.total - self.pending.len(), self.total)
    }

    pub fn absorb(&mut self, batch: FetchedReleases) -> Option<Error> {
        let settled = batch.rows.len() + batch.failures() + batch.no_stable_release;
        let aggregate = &mut self.aggregate;
        aggregate.unchecked = aggregate.unchecked.saturating_sub(settled);
        aggregate.no_stable_release += batch.no_stable_release;
        aggregate.fetched_at_millis = batch.fetched_at_millis;
        aggregate.first_failure = aggregate.first_failure.take().or(batch.first_failure);
        let first_policy_failure =
            batch.policy_failure.filter(|_| aggregate.policy_failure.is_none());
        aggregate.policy_failure =
            aggregate.policy_failure.take().or_else(|| first_policy_failure.clone());
        for (ecosystem, count) in batch.failed {
            *aggregate.failed.entry(ecosystem).or_default() += count;
        }
        aggregate.rows.extend(batch.rows);
        aggregate.license_concerns.extend(batch.license_concerns);
        first_policy_failure
    }

    pub fn snapshot(&self) -> ReleaseFetch {
        ReleaseFetch::Fetched(Box::new(self.aggregate.clone()))
    }
}

#[derive(Debug, Clone)]
pub enum ReleaseFetch {
    Offline,
    Fetched(Box<FetchedReleases>),
}

impl FetchedReleases {
    fn record_failure(&mut self, ecosystem: Ecosystem, error: &Error) {
        *self.failed.entry(ecosystem).or_default() += 1;
        if self.first_failure.is_none() {
            self.first_failure = Some(error.clone());
        }
    }

    pub fn failures(&self) -> usize {
        self.failed.values().sum()
    }

    pub fn incident(&self) -> Option<Error> {
        self.first_failure.clone().or_else(|| {
            (self.no_stable_release > 0).then(|| Error::DependencyInsights {
                reason: DependencyInsightsRejection::ReleaseRequestFailed {
                    ecosystem: RELEASE_INCIDENT_SCOPE.to_owned(),
                    detail: NO_STABLE_RELEASE.to_owned(),
                },
            })
        })
    }
}

fn release_update(
    ecosystem: Ecosystem,
    releases: &ReleaseAvailability,
    resolved: &str,
) -> Result<Option<UpdateKind>> {
    let Some(latest) =
        releases.latest_stable_overall.as_deref().filter(|_| releases.state == ReleaseState::Known)
    else {
        return Ok(None);
    };
    let latest = parse_version(ecosystem, latest)?;
    let resolved = parse_version(ecosystem, resolved)?;
    Ok((latest > resolved).then(|| update_kind(&resolved, &latest)))
}

#[derive(Clone, Copy)]
pub enum ReleaseLookup<'a> {
    Cached,
    Network(&'a dyn providers::release::ReleaseTransport),
}

type ReleaseKey<'a> = [&'a str; 4];

fn release_key<'a>(
    row: &'a DependencyInsight,
    resolved: &'a ResolvedVersion,
    policies: &DependencyPolicyState,
) -> ReleaseKey<'a> {
    let mut key =
        [row.identity.ecosystem.name(), &row.identity.name, &row.declared.raw, &resolved.version];
    if policies.cooldown.days_for(Ecosystem::Npm) > 0 && row.identity.ecosystem == Ecosystem::Npm {
        key[0] = shared_types::dependency_insights::NPM_RELEASE_TIMES_CACHE_KEY;
    }
    key
}

async fn settle_release<'a>(
    settings: DependencyInsightSettings,
    key: ReleaseKey<'a>,
    row: &'a DependencyInsight,
    transport: &'a dyn providers::release::ReleaseTransport,
) -> (ReleaseKey<'a>, Result<ReleaseAvailability>) {
    let [_, _, constraint, installed] = key;
    let looked_up = providers::release::lookup_release(
        &settings,
        &row.identity,
        constraint,
        Some(installed),
        key[0] == shared_types::dependency_insights::NPM_RELEASE_TIMES_CACHE_KEY,
        transport,
    )
    .await;
    (key, looked_up)
}

pub async fn fetch_release_rows<F, Fut, C, E>(
    inventory: &[DependencyInsight],
    policies: &DependencyPolicyState,
    cache: Option<&Engine>,
    lookup: ReleaseLookup<'_>,
    load_settings: F,
    checkpoint: C,
) -> std::result::Result<ReleaseFetch, E>
where
    F: Fn() -> Fut,
    Fut: Future<Output = std::result::Result<DependencyInsightSettings, E>>,
    C: Fn() -> std::result::Result<(), E>,
    E: From<Error>,
{
    let initial = load_settings().await?;
    let network = match lookup {
        ReleaseLookup::Cached => None,
        ReleaseLookup::Network(transport) => Some(transport),
    };
    if network.is_some() && !online_scan_available(&initial) {
        return Ok(ReleaseFetch::Offline);
    }
    let now_ms = now_millis()?;
    let now = u64::try_from(now_ms / 1000).map_err(|error| invalid(&error.to_string()))?;
    let candidates: Vec<_> = inventory
        .iter()
        .filter(|row| {
            row.identity.source == PackageSource::Registry
                && initial.enabled_ecosystems.contains(&row.identity.ecosystem)
        })
        .filter_map(|row| row.resolved.as_ref().map(|resolved| (row, resolved)))
        .collect();
    let mut admitted_keys = std::collections::BTreeSet::new();
    let total = candidates.len();
    let candidates: Vec<_> = candidates
        .into_iter()
        .filter(|(row, _)| {
            if !row.identity.has_release_source()
                || network.is_some_and(|transport| transport.withholds(&row.identity))
            {
                return false;
            }
            let key = release_cache_key(row);
            admitted_keys.contains(&key)
                || (admitted_keys.len() < MAX_ONLINE_SCAN_ROWS && admitted_keys.insert(key))
        })
        .collect();
    let unchecked = total - candidates.len();
    let mut fetch = FetchedReleases {
        rows: Vec::new(),
        failed: BTreeMap::new(),
        first_failure: None,
        no_stable_release: 0,
        unchecked,
        uncached: Vec::new(),
        policy_failure: None,
        license_concerns: Vec::new(),
        today: now_ms.div_euclid(MILLIS_PER_DAY),
        fetched_at_millis: now_ms,
    };
    let mut settled: BTreeMap<ReleaseKey<'_>, Result<ReleaseAvailability>> = BTreeMap::new();
    let mut missing: BTreeMap<ReleaseKey<'_>, &DependencyInsight> = BTreeMap::new();
    {
        let held = cache.map(Engine::snapshot).transpose()?;
        for &(row, resolved) in &candidates {
            checkpoint()?;
            let key = release_key(row, resolved, policies);
            if settled.contains_key(&key) || missing.contains_key(&key) {
                continue;
            }
            let cached = held.as_ref().map(|releases| {
                let age = RELEASE_CACHE_MAX_AGE_SECONDS;
                store::get_registry_release_cache(releases, &key, now, age)
            });
            match cached.transpose()?.flatten() {
                Some(availability) => {
                    settled.insert(key, Ok(availability));
                }
                None => {
                    missing.insert(key, row);
                }
            }
        }
    }
    if let Some(transport) = network {
        let mut queued = missing.into_iter();
        let mut running = FuturesUnordered::new();
        loop {
            while running.len() < RELEASE_LOOKUP_CONCURRENCY {
                let Some((key, row)) = queued.next() else {
                    break;
                };
                checkpoint()?;
                let current = load_settings().await?;
                current.validated()?;
                if !online_scan_available(&current) {
                    return Ok(ReleaseFetch::Offline);
                }
                if current.enabled_ecosystems.contains(&row.identity.ecosystem) {
                    running.push(settle_release(current, key, row, transport));
                }
            }
            let Some((key, looked_up)) = running.next().await else {
                break;
            };
            if let (Some(cache), Ok(availability)) = (cache, &looked_up) {
                store::put_registry_release_cache(cache, &key, now, availability)?;
            }
            settled.insert(key, looked_up);
        }
    }
    for (row, resolved) in candidates {
        let ecosystem = row.identity.ecosystem;
        let availability = match settled.get(&release_key(row, resolved, policies)) {
            Some(Ok(availability)) => availability.clone(),
            Some(Err(error)) => {
                fetch.record_failure(ecosystem, error);
                continue;
            }
            None => {
                if network.is_none() {
                    fetch.unchecked += 1;
                    fetch.uncached.push(row.clone());
                }
                continue;
            }
        };
        let update = match release_update(ecosystem, &availability, &resolved.version) {
            Ok(update) => update,
            Err(error) => {
                fetch.record_failure(ecosystem, &error);
                continue;
            }
        };
        let Some(latest) = availability.latest_stable_overall.clone() else {
            if availability.state == ReleaseState::Known {
                fetch.no_stable_release += 1;
            }
            continue;
        };
        let target = if update.is_some() { latest.as_str() } else { resolved.version.as_str() };
        let advisories: Vec<String> = row
            .findings
            .iter()
            .filter(|finding| !finding.withdrawn)
            .map(|finding| finding.identifier.primary.clone())
            .collect();
        let input = StatusInput {
            ecosystem,
            package: &row.identity.name,
            manifest: Some(&row.identity.manifest_path),
            current: &resolved.version,
            latest: target,
            release_day: availability.latest_release_day,
            advisories: &advisories,
        };
        let status = match evaluate(&input, policies, fetch.today) {
            Ok(status) => {
                let risk = risk_group(&status, update);
                ReleaseStatus::Evaluated { status, risk }
            }
            Err(error) => {
                fetch.policy_failure.get_or_insert(error);
                ReleaseStatus::PolicyEvaluationFailed
            }
        };
        fetch.rows.push(DependencyReleaseRow {
            identity: row.identity.clone(),
            resolved_version: resolved.version.clone(),
            latest,
            wanted: availability.latest_within_constraint.clone(),
            update,
            status,
            latest_release_day: availability.latest_release_day,
            release_days: availability.release_days,
            license: availability.license.filter(|_| online_scan_available(&initial)),
        });
    }
    Ok(ReleaseFetch::Fetched(Box::new(fetch)))
}
