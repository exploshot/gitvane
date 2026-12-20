use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use dependency_insights::bump::{plan_bump, transitive_refusal};
use dependency_insights::inventory::{LockInventory, inventory_with_direct};
use dependency_insights::locate::{lockfile_location, span_location};
use dependency_insights::revision::{
    MANIFEST_NAMES, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, RELATED_NAMES, analyze,
};
use dependency_insights::usage::{UsageIndex, UsageMatcher};
use git_engine::{
    FirstParentWindow, RevisionBlobReader, RevisionBlobSource, RevisionTreeListingTruncation,
    TreeScan,
};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::MAX_USAGES;
use shared_types::dependency_insights::RELEASE_CACHE_MAX_AGE_SECONDS;
use shared_types::{
    BumpTarget, DEPENDENCY_ECOSYSTEMS, DependencyBumpPlan, DependencyIdentity, DependencyInsight,
    DependencyInventory, DependencyInventoryOutcome, DependencyInventoryRead, DependencyLocations,
    DependencyNotice, DependencyOrigin, DependencyOriginOutcome, DependencyPath,
    DependencyReadLimit, DependencyRelation, DependencyRevision, DependencyTreeView,
    DependencyUnavailable, DependencyUsage, DependencyUsageQuery, DependencyUsageReport, Ecosystem,
};
use store::engine::Engine;

use crate::reads::{ReadOperation, ReadResult};

type Documents = BTreeMap<String, Vec<u8>>;

pub const ORIGIN_WALK_COMMIT_CAP: usize = 2_000;
const DOCUMENT_UNREADABLE: &str = "dependency document is truncated or not utf-8";
const USAGE_LINE_INVALID: &str = "usage line number does not fit";
const BUMP_PLAN_DIVERGES: &str = "the plan differs from the one derived from the current manifest";
const LOCKFILE_NAME_COUNT: usize = 4;
const CLOCK_BEFORE_EPOCH: &str = "system clock is before the unix epoch";
const ORIGIN_TIMESTAMP_INVALID: &str = "dependency origin commit time is negative";
const DEPENDENCY_INDEX_CAPACITY: usize = 4;
const SINGLE_ENTRY: usize = 1;
const TREE_CAPACITY: usize = 8;
const ORIGIN_WALK_CAPACITY: usize = 8;
const USAGE_FALLBACK_CAPACITY: usize = 16;
const USAGE_HIT_CAPACITY: usize = 4 * git_engine::MAX_GREP_MATCHES;
const DEPENDENCY_INDEX_POISONED: &str = "dependency index lock is poisoned";
const PATH_SEPARATOR: char = '/';
const USAGE_SLOT_MISSING: &str = "usage index has no slot for the package";

type Bounded<K, T> = Mutex<VecDeque<(K, Arc<T>)>>;

#[derive(Default)]
pub struct DependencyIndex {
    revisions: Bounded<(String, String), RevisionIndex>,
    computations: AtomicUsize,
}

#[derive(Default)]
struct RevisionIndex {
    repository: String,
    oid: String,
    full: Bounded<(), DependencyInventoryRead>,
    documents: Mutex<Documents>,
    trees: Bounded<String, DependencyTreeView>,
    usages: SharedUsages,
    fallbacks: Bounded<(DependencyIdentity, Vec<String>), UsageScan>,
    origins: Bounded<(String, Ecosystem), OriginSteps>,
}

#[derive(Default)]
struct SharedUsages {
    done: Mutex<Option<Arc<UsageScan>>>,
    progress: Mutex<Option<UsageScan>>,
}

struct UsageScan {
    index: UsageIndex,
    scan: TreeScan,
}

impl DependencyIndex {
    pub fn computations(&self) -> usize {
        self.computations.load(Ordering::Relaxed)
    }

    fn computed(&self) {
        self.computations.fetch_add(1, Ordering::Relaxed);
    }

    fn revision(&self, path: &str, revision: &str) -> Result<Arc<RevisionIndex>> {
        let repository = git_engine::repository_identity(path)?.to_string_lossy().into_owned();
        let oid = resolve(path, revision)?;
        let key = (repository.clone(), oid.clone());
        memo(&self.revisions, key, DEPENDENCY_INDEX_CAPACITY, || {
            Ok(RevisionIndex { repository, oid, ..RevisionIndex::default() })
        })
    }

    fn full(
        &self,
        path: &str,
        entry: &RevisionIndex,
        cache: Option<&Engine>,
    ) -> Result<Arc<DependencyInventoryRead>> {
        memo(&entry.full, (), SINGLE_ENTRY, || {
            self.computed();
            inventory_of(path, &entry.repository, &entry.oid, cache)
        })
    }

    fn documents(
        &self,
        path: &str,
        entry: &RevisionIndex,
        wanted: impl IntoIterator<Item = String>,
    ) -> Result<Documents> {
        let wanted: BTreeSet<String> = wanted.into_iter().collect();
        let mut documents = locked(&entry.documents)?;
        let missing: Vec<String> =
            wanted.iter().filter(|name| !documents.contains_key(*name)).cloned().collect();
        if !missing.is_empty() {
            self.computed();
            let source = RevisionBlobSource::open(path)?;
            let (read, truncated) = read_documents(&source.revision(&entry.oid)?, missing)?;
            if truncated {
                return Err(Error::Validation { reason: DOCUMENT_UNREADABLE.to_owned() });
            }
            documents.extend(read);
        }
        Ok(wanted
            .into_iter()
            .filter_map(|name| documents.get_key_value(&name))
            .map(|(name, bytes)| (name.clone(), bytes.clone()))
            .collect())
    }

    fn shared_usages(
        &self,
        path: &str,
        entry: &RevisionIndex,
        cache: Option<&Engine>,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<Arc<UsageScan>> {
        let done = || locked(&entry.usages.done).map(|done| done.clone());
        if let Some(scan) = done()? {
            return Ok(scan);
        }
        let mut progress = locked(&entry.usages.progress)?;
        if let Some(scan) = done()? {
            return Ok(scan);
        }
        let mut partial = match progress.take() {
            Some(partial) => partial,
            None => {
                let read = self.full(path, entry, cache)?;
                let identities = read
                    .direct
                    .iter()
                    .map(|row| &row.identity)
                    .chain(read.inventory.nodes.iter().map(|node| &node.identity));
                UsageScan::of(UsageIndex::new(identities, USAGE_HIT_CAPACITY))
            }
        };
        self.computed();
        if let Err(error) = partial.run(path, Some(&entry.oid), &[], checkpoint) {
            *progress = Some(partial);
            return Err(error);
        }
        let finished = Arc::new(partial);
        *locked(&entry.usages.done)? = Some(Arc::clone(&finished));
        Ok(finished)
    }
}

fn locked<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| Error::Ipc { detail: DEPENDENCY_INDEX_POISONED.to_owned() })
}

fn memo<K: PartialEq, T>(
    slot: &Bounded<K, T>,
    key: K,
    capacity: usize,
    build: impl FnOnce() -> Result<T>,
) -> Result<Arc<T>> {
    let known = |entries: &VecDeque<(K, Arc<T>)>, key: &K| {
        entries.iter().find(|(known, _)| known == key).map(|(_, found)| Arc::clone(found))
    };
    if let Some(found) = known(&locked(slot)?, &key) {
        return Ok(found);
    }
    let built = Arc::new(build()?);
    let mut entries = locked(slot)?;
    if let Some(found) = known(&entries, &key) {
        return Ok(found);
    }
    entries.push_front((key, Arc::clone(&built)));
    entries.truncate(capacity);
    Ok(built)
}

fn scoped(read: &DependencyInventoryRead, ecosystems: &[Ecosystem]) -> DependencyInventoryRead {
    let wanted = |ecosystem: &Ecosystem| ecosystems.contains(ecosystem);
    let manifest_in_scope = |manifest: &str| {
        ecosystems.iter().any(|ecosystem| {
            let name = ecosystem.manifest_file_name();
            manifest
                .strip_suffix(name)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with(PATH_SEPARATOR))
        })
    };
    DependencyInventoryRead {
        inventory: DependencyInventory {
            revision_oid: read.inventory.revision_oid.clone(),
            ecosystems: ecosystems.iter().copied().collect::<BTreeSet<_>>().into_iter().collect(),
            nodes: read
                .inventory
                .nodes
                .iter()
                .filter(|node| wanted(&node.identity.ecosystem))
                .cloned()
                .collect(),
            truncated: read.inventory.truncated,
        },
        direct: read.direct.iter().filter(|row| wanted(&row.identity.ecosystem)).cloned().collect(),
        incomplete: read.incomplete,
        notices: read
            .notices
            .iter()
            .filter(|notice| manifest_in_scope(notice_manifest(notice)))
            .cloned()
            .collect(),
    }
}

fn notice_manifest(notice: &DependencyNotice) -> &str {
    match notice {
        DependencyNotice::AmbiguousLockfiles { manifest, .. }
        | DependencyNotice::UnreadableLockfile { manifest, .. }
        | DependencyNotice::UnreadableManifest { manifest, .. } => manifest,
    }
}

pub fn read_inventory(
    path: &str,
    revision: &DependencyRevision,
    ecosystems: &[Ecosystem],
    cache: Option<&Engine>,
    index: &DependencyIndex,
) -> Result<DependencyInventoryOutcome> {
    let read =
        index.revision(path, revision.as_str()).and_then(|entry| index.full(path, &entry, cache));
    settle(
        read.map(|read| DependencyInventoryOutcome::Ready(scoped(&read, ecosystems))),
        |reason| DependencyInventoryOutcome::Unavailable { reason },
    )
}

pub fn read_origin(
    path: &str,
    revision: &DependencyRevision,
    manifest: &str,
    identity: &DependencyIdentity,
    index: &DependencyIndex,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyOriginOutcome> {
    settle(origin_at(path, revision, manifest, identity, index, checkpoint), |reason| {
        DependencyOriginOutcome::Unavailable { reason }
    })
}

fn manifest_unknown(manifest: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestNotInInventory {
            manifest: manifest.to_owned(),
        },
    }
}

fn same_declaration(row: &DependencyIdentity, wanted: &DependencyIdentity) -> bool {
    row.ecosystem == wanted.ecosystem
        && row.name == wanted.name
        && row.alias_of == wanted.alias_of
        && row.source == wanted.source
        && row.manifest_path == wanted.manifest_path
}

pub fn read_tree(
    path: &str,
    revision: &DependencyRevision,
    manifest: &str,
    cache: Option<&Engine>,
    index: &DependencyIndex,
) -> Result<DependencyTreeView> {
    let entry = index.revision(path, revision.as_str())?;
    let tree = memo(&entry.trees, manifest.to_owned(), TREE_CAPACITY, || {
        let read = index.full(path, &entry, cache)?;
        let lockfiles = index.documents(
            path,
            &entry,
            read.inventory
                .nodes
                .iter()
                .filter(|node| node.manifest == manifest)
                .filter_map(|node| node.lockfile.clone()),
        )?;
        index.computed();
        dependency_insights::tree::dependency_tree(&read.inventory, manifest, &lockfiles)
    })?;
    Ok(DependencyTreeView::clone(&tree))
}

pub fn read_paths(
    path: &str,
    revision: &DependencyRevision,
    identity: &DependencyIdentity,
    cache: Option<&Engine>,
    index: &DependencyIndex,
) -> Result<Vec<DependencyPath>> {
    let entry = index.revision(path, revision.as_str())?;
    let read = index.full(path, &entry, cache)?;
    dependency_insights::tree::dependency_paths(&read.inventory, identity)
}

pub fn read_locations(
    path: &str,
    revision: &DependencyRevision,
    identity: &DependencyIdentity,
    cache: Option<&Engine>,
    index: &DependencyIndex,
) -> Result<DependencyLocations> {
    let entry = index.revision(path, revision.as_str())?;
    let read = index.full(path, &entry, cache)?;
    let direct = read.direct.iter().find(|row| same_declaration(&row.identity, identity));
    let (lockfile, name, version, manifest, resolved_span) = match direct {
        Some(row) => {
            let resolved = row.resolved.as_ref();
            (
                resolved.map(|resolved| resolved.lockfile_path.clone()),
                row.identity.name.clone(),
                resolved.map(|resolved| resolved.version.clone()),
                row.declared.span.map(|span| span_location(&row.identity.manifest_path, &span)),
                resolved.and_then(|resolved| resolved.span),
            )
        }
        None => {
            let node = read
                .inventory
                .nodes
                .iter()
                .find(|node| {
                    node.manifest == identity.manifest_path
                        && node.identity.name == identity.name
                        && node.identity.source == identity.source
                        && identity
                            .version
                            .as_deref()
                            .is_none_or(|wanted| node.resolved_version == wanted)
                })
                .ok_or_else(|| manifest_unknown(&identity.manifest_path))?;
            (
                node.lockfile.clone(),
                node.identity.name.clone(),
                Some(node.resolved_version.clone()),
                None,
                node.span,
            )
        }
    };
    let located = match (lockfile, version) {
        (Some(lockfile), Some(version)) => match resolved_span {
            Some(span) => Some(span_location(&lockfile, &span)),
            None => {
                let documents = index.documents(path, &entry, [lockfile.clone()])?;
                documents
                    .get(&lockfile)
                    .and_then(|bytes| lockfile_location(&lockfile, bytes, &name, &version))
            }
        },
        _ => None,
    };
    Ok(DependencyLocations { manifest, lockfile: located })
}

impl UsageScan {
    fn of(index: UsageIndex) -> Self {
        Self { index, scan: TreeScan::default() }
    }

    fn run(
        &mut self,
        path: &str,
        revision: Option<&str>,
        pathspecs: &[String],
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let ecosystems = self.index.ecosystems();
        let select = |file: &str| dependency_insights::usage::wanted(&ecosystems, file);
        let index = &mut self.index;
        git_engine::scan_tree(
            path,
            revision,
            pathspecs,
            &mut self.scan,
            &select,
            checkpoint,
            &mut |file, bytes| {
                index.visit(file, bytes);
                true
            },
        )
    }

    fn covers(&self, identity: &DependencyIdentity) -> bool {
        !self.scan.truncated && self.index.usages(identity).is_some_and(|(_, over)| !over)
    }
}

fn package_scan(
    path: &str,
    revision: Option<&str>,
    pathspecs: &[String],
    identity: &DependencyIdentity,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<UsageScan> {
    let mut scan = UsageScan::of(UsageIndex::single(identity, git_engine::MAX_GREP_MATCHES)?);
    scan.run(path, revision, pathspecs, checkpoint)?;
    Ok(scan)
}

fn within(path: &str, pathspecs: &[String]) -> bool {
    pathspecs.is_empty()
        || pathspecs.iter().any(|spec| {
            path.strip_prefix(spec.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(PATH_SEPARATOR))
        })
}

pub fn read_usages(
    path: &str,
    query: &DependencyUsageQuery,
    cache: Option<&Engine>,
    index: &DependencyIndex,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyUsageReport> {
    query.validated()?;
    let pathspecs = UsageMatcher::pathspecs(&query.roots, &query.identity);
    let scan = match query.revision.as_deref() {
        Some(revision) => {
            let entry = index.revision(path, revision)?;
            let shared = index.shared_usages(path, &entry, cache, checkpoint)?;
            if let Some(error) = shared.index.unmatchable(&query.identity) {
                return Err(error.clone());
            }
            if shared.covers(&query.identity) {
                shared
            } else {
                let key = (query.identity.clone(), pathspecs.clone());
                memo(&entry.fallbacks, key, USAGE_FALLBACK_CAPACITY, || {
                    index.computed();
                    package_scan(path, Some(&entry.oid), &pathspecs, &query.identity, checkpoint)
                })?
            }
        }
        None => Arc::new(package_scan(path, None, &pathspecs, &query.identity, checkpoint)?),
    };
    let (hits, slot_over_cap) = scan
        .index
        .usages(&query.identity)
        .ok_or_else(|| Error::Validation { reason: USAGE_SLOT_MISSING.to_owned() })?;
    let mut usages = Vec::new();
    for hit in hits.iter().filter(|hit| within(&hit.path, &pathspecs)) {
        let line = u32::try_from(hit.line)
            .map_err(|_| Error::Validation { reason: USAGE_LINE_INVALID.to_owned() })?;
        usages.push(DependencyUsage {
            path: hit.path.clone(),
            line,
            column: hit.column,
            text: hit.text.clone(),
            kind: hit.kind,
        });
    }
    let scan_over_cap = scan.scan.truncated || slot_over_cap;
    let over_cap = usages.len() > MAX_USAGES;
    usages.truncate(MAX_USAGES);
    if scan_over_cap && usages.is_empty() {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::UsageScanOverCap {
                limit: u64::try_from(git_engine::MAX_GREP_MATCHES)
                    .map_err(|_| Error::Validation { reason: USAGE_LINE_INVALID.to_owned() })?,
            },
        });
    }
    Ok(DependencyUsageReport { usages, truncated: scan_over_cap || over_cap })
}

fn now_unix() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|_| Error::Validation { reason: CLOCK_BEFORE_EPOCH.to_owned() })
}

fn cached_target(
    row: &DependencyInsight,
    target: &BumpTarget,
    database: Option<&store::StoreHandle>,
) -> Result<String> {
    let unavailable = || Error::DependencyInsights {
        reason: DependencyInsightsRejection::ReleaseDataUnavailable {
            package: row.identity.name.clone(),
        },
    };
    if let BumpTarget::Fixed(version) = target {
        return Ok(version.clone());
    }
    let (Some(database), Some(resolved)) = (database, row.resolved.as_ref()) else {
        return Err(unavailable());
    };
    let parts = [
        row.identity.ecosystem.name(),
        row.identity.name.as_str(),
        row.declared.raw.as_str(),
        resolved.version.as_str(),
    ];
    let releases = store::get_registry_release_cache(
        database,
        &parts,
        now_unix()?,
        RELEASE_CACHE_MAX_AGE_SECONDS,
    )?
    .ok_or_else(unavailable)?;
    let chosen = match target {
        BumpTarget::Latest => releases.latest_stable_overall,
        BumpTarget::Wanted => releases.latest_within_constraint,
        BumpTarget::Fixed(_) => None,
    };
    chosen.ok_or_else(unavailable)
}

pub fn read_bump_plan(
    path: &str,
    revision: &DependencyRevision,
    identity: &DependencyIdentity,
    target: &BumpTarget,
    cache: Option<&Engine>,
    database: Option<&store::StoreHandle>,
    index: &DependencyIndex,
) -> Result<DependencyBumpPlan> {
    let entry = index.revision(path, revision.as_str())?;
    let read = index.full(path, &entry, cache)?;
    let Some(row) = read.direct.iter().find(|row| same_declaration(&row.identity, identity)) else {
        let transitive = read.inventory.nodes.iter().find(|node| {
            node.manifest == identity.manifest_path
                && node.identity.name == identity.name
                && matches!(node.relation, DependencyRelation::Transitive { .. })
        });
        let lockfile = transitive.and_then(|node| node.lockfile.as_deref());
        return Err(match lockfile {
            Some(lockfile) => transitive_refusal(lockfile, &identity.name),
            None => manifest_unknown(&identity.manifest_path),
        });
    };
    let to = cached_target(row, target, database)?;
    let documents = index.documents(path, &entry, [identity.manifest_path.clone()])?;
    let bytes = documents
        .get(&identity.manifest_path)
        .ok_or_else(|| manifest_unknown(&identity.manifest_path))?;
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::Validation { reason: DOCUMENT_UNREADABLE.to_owned() })?;
    plan_bump(row, text, &to)
}

fn working_documents(path: &str, manifest: &str) -> Result<Documents> {
    let limit = u64::try_from(MAX_REVISION_BYTES)
        .map_err(|_| Error::Validation { reason: DOCUMENT_UNREADABLE.to_owned() })?;
    let root = std::path::Path::new(path);
    let names = MANIFEST_NAMES.iter().chain(RELATED_NAMES[..LOCKFILE_NAME_COUNT].iter());
    let mut documents = Documents::new();
    for relative in ancestor_paths(manifest, names) {
        if let Some(text) = git_engine::read_project_file(root, &relative, limit)? {
            documents.insert(relative, text.into_bytes());
        }
    }
    Ok(documents)
}

pub fn apply_bump(path: &str, plan: &DependencyBumpPlan) -> Result<usize> {
    let plan = plan.validated()?;
    let manifest = plan.identity.manifest_path.as_str();
    let documents = working_documents(path, manifest)?;
    let current = documents
        .get(manifest)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or_else(|| manifest_unknown(manifest))?;
    if plan.files.iter().any(|file| file.preimage.as_deref() != Some(current)) {
        return Err(Error::WorkingFileStale { path: manifest.to_owned() });
    }
    let (rows, _) = analyze(&documents, &[plan.identity.ecosystem])?;
    let row = rows
        .iter()
        .find(|row| same_declaration(&row.identity, &plan.identity))
        .ok_or_else(|| manifest_unknown(manifest))?;
    if plan_bump(row, current, &plan.to)? != *plan {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::BumpPlanInvalid {
                detail: BUMP_PLAN_DIVERGES.to_owned(),
            },
        });
    }
    git_engine::write_project_files(path, &plan.files, &[manifest])
}

pub async fn fetch_dependency_inventory<R, F>(
    read: &R,
    revision: DependencyRevision,
    ecosystems: Vec<Ecosystem>,
) -> Result<DependencyInventoryOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyInventory { revision, ecosystems })
        .await?
        .into_dependency_inventory()
}

pub async fn fetch_dependency_origin<R, F>(
    read: &R,
    revision: DependencyRevision,
    identity: DependencyIdentity,
) -> Result<DependencyOriginOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let manifest = identity.manifest_path.clone();
    read(ReadOperation::DependencyOrigin { revision, manifest, identity })
        .await?
        .into_dependency_origin()
}

pub async fn fetch_dependency_tree<R, F>(
    read: &R,
    revision: DependencyRevision,
    manifest: String,
) -> Result<DependencyTreeView>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyTree { revision, manifest }).await?.into_dependency_tree()
}

pub async fn fetch_dependency_paths<R, F>(
    read: &R,
    revision: DependencyRevision,
    identity: DependencyIdentity,
) -> Result<Vec<DependencyPath>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyPaths { revision, identity }).await?.into_dependency_paths()
}

pub async fn fetch_dependency_locations<R, F>(
    read: &R,
    revision: DependencyRevision,
    identity: DependencyIdentity,
) -> Result<DependencyLocations>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyLocations { revision, identity })
        .await?
        .into_dependency_locations()
}

pub async fn fetch_dependency_usages<R, F>(
    read: &R,
    query: DependencyUsageQuery,
) -> Result<DependencyUsageReport>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyUsages { query }).await?.into_dependency_usages()
}

pub async fn fetch_dependency_bump_plan<R, F>(
    read: &R,
    revision: DependencyRevision,
    identity: DependencyIdentity,
    target: BumpTarget,
) -> Result<DependencyBumpPlan>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyBumpPlan { revision, identity, target })
        .await?
        .into_dependency_bump_plan()
}

fn settle<T>(result: Result<T>, unavailable: impl FnOnce(DependencyUnavailable) -> T) -> Result<T> {
    match result {
        Err(error) => classify(&error).map(unavailable).ok_or(error),
        ready => ready,
    }
}

fn classify(error: &Error) -> Option<DependencyUnavailable> {
    match error {
        error if error.is_repository_unavailable() => Some(DependencyUnavailable::Path),
        Error::Git { .. } | Error::Repo { .. } => Some(DependencyUnavailable::Repository),
        Error::RevisionNotFound { .. }
        | Error::RevisionInvalid { .. }
        | Error::RevisionNotCommit { .. }
        | Error::RevisionAmbiguous { .. } => Some(DependencyUnavailable::Revision),
        _ => None,
    }
}

fn resolve(path: &str, revision: &str) -> Result<String> {
    git_engine::resolve_revision(path, revision).map_err(|error| match error {
        Error::Validation { .. } => Error::RevisionInvalid { revision: revision.to_owned() },
        error => error,
    })
}

fn inventory_of(
    path: &str,
    repository_id: &str,
    oid: &str,
    cache: Option<&Engine>,
) -> Result<DependencyInventoryRead> {
    let ecosystems = &DEPENDENCY_ECOSYSTEMS;
    if let Some(engine) = cache
        && let Some(cached) =
            store::get_dependency_inventory(engine, repository_id, oid, ecosystems)?
    {
        return Ok(cached);
    }
    let source = RevisionBlobSource::open(path)?;
    let reader = source.revision(oid)?;
    let names = MANIFEST_NAMES.iter().chain(RELATED_NAMES.iter()).map(|name| (*name).to_owned());
    let listing = reader.list_blob_paths_by_name(&names.collect())?;
    let (documents, read_truncated) = read_documents(&reader, listing.paths)?;
    let incomplete = if listing.truncation != RevisionTreeListingTruncation::Complete {
        Some(DependencyReadLimit::TreeListing)
    } else if read_truncated {
        Some(DependencyReadLimit::Documents)
    } else {
        None
    };
    let LockInventory { inventory: mut computed, direct, notices, .. } =
        inventory_with_direct(documents, ecosystems, oid)?;
    computed.truncated |= incomplete.is_some();
    let read = DependencyInventoryRead { inventory: computed, direct, incomplete, notices };
    if let Some(engine) = cache {
        store::put_dependency_inventory(engine, repository_id, oid, ecosystems, &read)?;
    }
    Ok(read)
}

fn read_documents(
    reader: &RevisionBlobReader<'_>,
    paths: impl IntoIterator<Item = String>,
) -> Result<(Documents, bool)> {
    let mut documents = Documents::new();
    let mut total = 0usize;
    let mut truncated = false;
    for path in paths {
        let bytes = match reader.read_blob_bytes(&path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(Error::Validation { .. }) => {
                truncated = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        total = total.saturating_add(bytes.len());
        if documents.len() >= MAX_REVISION_DOCUMENTS || total > MAX_REVISION_BYTES {
            return Ok((documents, true));
        }
        documents.insert(path, bytes);
    }
    Ok((documents, truncated))
}

pub fn origin_documents(manifest: &str) -> Vec<String> {
    ancestor_paths(manifest, MANIFEST_NAMES.iter().chain(RELATED_NAMES.iter()))
}

fn ancestor_paths<'a>(
    manifest: &str,
    names: impl Iterator<Item = &'a &'static str> + Clone,
) -> Vec<String> {
    let mut directories = vec![String::new()];
    if let Some((directory, _)) = manifest.rsplit_once('/') {
        let mut prefix = String::new();
        for part in directory.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            directories.push(prefix.clone());
        }
    }
    directories
        .iter()
        .flat_map(|directory| {
            names.clone().map(move |name| {
                if directory.is_empty() {
                    (*name).to_owned()
                } else {
                    format!("{directory}/{name}")
                }
            })
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Direct,
    Transitive,
}

type Sighting = Option<(HashSet<DependencyIdentity>, bool)>;

struct Presence {
    direct: Sighting,
    transitive: Sighting,
}

struct Step {
    blobs: Vec<Option<String>>,
    presence: Option<Arc<Presence>>,
}

struct OriginSteps {
    window: FirstParentWindow,
    paths: Vec<String>,
    steps: Mutex<Vec<Arc<Step>>>,
}

fn sighting(found: Result<(HashSet<DependencyIdentity>, bool)>) -> Result<Sighting> {
    match found {
        Err(Error::DependencyInsights { .. }) => Ok(None),
        found => found.map(Some),
    }
}

fn seen(sighting: &Sighting, identity: &DependencyIdentity) -> Option<bool> {
    let (identities, conclusive) = sighting.as_ref()?;
    let found = identities.contains(identity);
    (found || *conclusive).then_some(found)
}

impl Presence {
    fn of(documents: &Documents, sha: &str, ecosystem: Ecosystem) -> Result<Self> {
        let direct = sighting(analyze(documents, &[ecosystem]).map(|(rows, notices)| {
            (rows.into_iter().map(|row| row.identity).collect(), notices.is_empty())
        }))?;
        let transitive =
            sighting(inventory_with_direct(documents.clone(), &[ecosystem], sha).map(
                |LockInventory { inventory, omitted, notices, .. }| {
                    let identities = inventory
                        .nodes
                        .into_iter()
                        .filter(|node| {
                            matches!(node.relation, DependencyRelation::Transitive { .. })
                        })
                        .map(|node| node.identity)
                        .collect();
                    (identities, !omitted && notices.is_empty())
                },
            ))?;
        Ok(Self { direct, transitive })
    }

    fn verdict(&self, identity: &DependencyIdentity, kind: &mut Option<Kind>) -> Option<bool> {
        match *kind {
            Some(Kind::Direct) => seen(&self.direct, identity),
            Some(Kind::Transitive) => seen(&self.transitive, identity),
            None => {
                let direct = seen(&self.direct, identity);
                if direct == Some(true) {
                    *kind = Some(Kind::Direct);
                    return direct;
                }
                let found = seen(&self.transitive, identity);
                if found == Some(true) {
                    *kind = Some(Kind::Transitive);
                    return found;
                }
                direct.and(found)
            }
        }
    }
}

impl OriginSteps {
    fn step(
        &self,
        position: usize,
        sha: &str,
        source: &RevisionBlobSource,
        ecosystem: Ecosystem,
        index: &DependencyIndex,
    ) -> Result<Arc<Step>> {
        let previous = {
            let steps = locked(&self.steps)?;
            if let Some(step) = steps.get(position) {
                return Ok(Arc::clone(step));
            }
            position.checked_sub(1).and_then(|before| steps.get(before)).cloned()
        };
        let reader = source.revision(sha)?;
        let blobs =
            self.paths.iter().map(|path| reader.blob_oid(path)).collect::<Result<Vec<_>>>()?;
        let presence = match previous {
            Some(previous) if previous.blobs == blobs => previous.presence.clone(),
            _ => {
                let (documents, truncated) = read_documents(&reader, self.paths.clone())?;
                if truncated {
                    None
                } else {
                    index.computed();
                    Some(Arc::new(Presence::of(&documents, sha, ecosystem)?))
                }
            }
        };
        let step = Arc::new(Step { blobs, presence });
        let mut steps = locked(&self.steps)?;
        if steps.len() == position {
            steps.push(Arc::clone(&step));
        }
        Ok(step)
    }
}

fn origin_at(
    path: &str,
    revision: &DependencyRevision,
    manifest: &str,
    identity: &DependencyIdentity,
    index: &DependencyIndex,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyOriginOutcome> {
    let entry = index.revision(path, revision.as_str())?;
    let origin = memo(
        &entry.origins,
        (manifest.to_owned(), identity.ecosystem),
        ORIGIN_WALK_CAPACITY,
        || {
            Ok(OriginSteps {
                window: git_engine::first_parent_window(path, &entry.oid, ORIGIN_WALK_COMMIT_CAP)?,
                paths: origin_documents(manifest),
                steps: Mutex::default(),
            })
        },
    )?;
    let source = RevisionBlobSource::open(path)?;
    let mut introduced = None;
    let mut window_truncated = origin.window.truncated;
    let mut kind = None;
    for (position, commit) in origin.window.commits.iter().enumerate() {
        checkpoint()?;
        let step = origin.step(position, &commit.sha, &source, identity.ecosystem, index)?;
        match step.presence.as_ref().and_then(|presence| presence.verdict(identity, &mut kind)) {
            Some(true) => introduced = Some(commit),
            Some(false) => {
                window_truncated = false;
                break;
            }
            None => return Ok(DependencyOriginOutcome::Unknown),
        }
    }
    let Some(commit) = introduced else {
        return Ok(if window_truncated {
            DependencyOriginOutcome::Unknown
        } else {
            DependencyOriginOutcome::Absent
        });
    };
    Ok(DependencyOriginOutcome::Found(DependencyOrigin {
        identity: identity.clone(),
        commit_oid: commit.sha.clone(),
        summary: commit.summary.clone(),
        author_time: u64::try_from(commit.author_time)
            .map_err(|_| Error::Validation { reason: ORIGIN_TIMESTAMP_INVALID.to_owned() })?,
        truncated: window_truncated,
    }))
}
