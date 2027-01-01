use std::cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dependency_insights::bump::{plan_bump, transitive_refusal};
use dependency_insights::inventory::{LockInventory, inventory_with_direct};
use dependency_insights::license_diff::package_concerns;
use dependency_insights::license_source::license_sources;
use dependency_insights::locate::{
    LicenseKey, apply_lockfile_licenses, local_cargo_licenses, local_cargo_row_licenses,
    local_node_licenses, lockfile_location, span_location,
};
use dependency_insights::revision::{
    MANIFEST_NAMES, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, RELATED_NAMES, analyze,
    document_limit, included_documents, is_document_of,
};
use dependency_insights::usage::{Declarations, UsageIndex};
use git_engine::{
    FirstParentWindow, RevisionBlobReader, RevisionBlobSource, RevisionTreeListing,
    RevisionTreeListingTruncation, TreeScan,
};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::MAX_USAGES;
use shared_types::dependency_insights::{
    RELEASE_CACHE_MAX_AGE_SECONDS, is_project_sbom, is_sbom_file, notice_blocks,
};
use shared_types::{
    BumpTarget, DEPENDENCY_ECOSYSTEMS, DependencyBumpPlan, DependencyIdentity, DependencyInsight,
    DependencyInventory, DependencyInventoryOutcome, DependencyInventoryRead, DependencyLocations,
    DependencyNode, DependencyNotice, DependencyOrigin, DependencyOriginOutcome, DependencyPath,
    DependencyReadLimit, DependencyRelation, DependencyRevision, DependencyTreeView,
    DependencyUnavailable, DependencyUsage, DependencyUsageQuery, DependencyUsageReport, Ecosystem,
    PackageSource,
};
use store::engine::Engine;

use crate::multiplan_imports::stable_id;
use crate::reads::{ReadOperation, ReadResult};

type Documents = BTreeMap<String, Vec<u8>>;

pub const ORIGIN_WALK_COMMIT_CAP: usize = 2_000;
const DOCUMENT_UNREADABLE: &str = "dependency document is truncated or not utf-8";
const USAGE_LINE_INVALID: &str = "usage line number does not fit";
const LIMIT_INVALID: &str = "dependency read limit does not fit in u64";
const BUMP_PLAN_DIVERGES: &str = "the plan differs from the one derived from the current manifest";
const LOCKFILE_NAME_COUNT: usize = 8;
const UNCOMPARED_SOURCES: [PackageSource; 4] = [
    PackageSource::Registry,
    PackageSource::PrivateRegistry,
    PackageSource::Path,
    PackageSource::Unsupported,
];
pub const UNREADABLE_DEPENDENCY_DOCUMENT: [u8; 1] = [0xff];
const CLOCK_BEFORE_EPOCH: &str = "system clock is before the unix epoch";
const ORIGIN_TIMESTAMP_INVALID: &str = "dependency origin commit time is negative";
const DEPENDENCY_INDEX_CAPACITY: usize = 4;
const SINGLE_ENTRY: usize = 1;
const ORIGIN_WALK_CAPACITY: usize = 8;
const ORIGIN_STEP_CAPACITY: usize = 4 * ORIGIN_WALK_COMMIT_CAP;
const USAGE_WAIT_TICK: Duration = Duration::from_millis(25);
const DEPENDENCY_INDEX_POISONED: &str = "dependency index lock is poisoned";
const PATH_SEPARATOR: char = '/';
const CHECKED_OUT: &str = "HEAD";
const USAGE_SLOT_MISSING: &str = "usage index has no slot for the package";

type Cell<T> = Arc<Mutex<Option<Arc<T>>>>;
type Bounded<K, T> = Mutex<VecDeque<(K, Cell<T>)>>;

struct Searched(Mutex<Vec<Ecosystem>>);

impl Default for Searched {
    fn default() -> Self {
        Self(Mutex::new(DEPENDENCY_ECOSYSTEMS.to_vec()))
    }
}

#[derive(Default)]
pub struct DependencyIndex {
    searched: Searched,
    revisions: Bounded<(String, String, Vec<Ecosystem>), RevisionIndex>,
    origins: Bounded<(String, String, Ecosystem), OriginSteps>,
    installed: Mutex<BTreeMap<PathBuf, Arc<InstalledLicenses>>>,
}

struct InstalledLicenses {
    locks: u64,
    licenses: BTreeMap<LicenseKey, String>,
    notice: Option<DependencyNotice>,
}

fn license_key(node: &DependencyNode) -> Option<LicenseKey> {
    let installable = node.identity.ecosystem == Ecosystem::Npm
        && node.identity.source == PackageSource::Registry;
    let lockfile = node.lockfile.clone().filter(|_| installable)?;
    Some((lockfile, node.identity.name.clone(), node.resolved_version.clone()))
}

pub fn awaits_installed_license(node: &DependencyNode) -> bool {
    node.license.is_none() && license_key(node).is_some()
}

#[derive(Default)]
struct RevisionIndex {
    repository: String,
    oid: String,
    ecosystems: Vec<Ecosystem>,
    full: Bounded<(), DependencyInventoryRead>,
    documents: Mutex<Documents>,
    usages: (Mutex<UsageState>, Condvar),
    window: Bounded<(), FirstParentWindow>,
}

#[derive(Default)]
enum UsageState {
    #[default]
    Pending,
    Partial(UsageScan),
    Running,
    Done(Arc<UsageScan>),
}

struct UsageScan {
    index: UsageIndex,
    scan: TreeScan,
}

impl DependencyIndex {
    fn revision(&self, path: &str, revision: &str) -> Result<Arc<RevisionIndex>> {
        let searched = locked(&self.searched.0)?.clone();
        self.revision_for(path, revision, searched)
    }

    fn revision_for(
        &self,
        path: &str,
        revision: &str,
        ecosystems: Vec<Ecosystem>,
    ) -> Result<Arc<RevisionIndex>> {
        let repository = git_engine::repository_identity(path)?.to_string_lossy().into_owned();
        let oid = git_engine::resolve_revision(path, revision)?;
        let key = (repository.clone(), oid.clone(), ecosystems.clone());
        memo(&self.revisions, key, DEPENDENCY_INDEX_CAPACITY, || {
            Ok(RevisionIndex { repository, oid, ecosystems, ..RevisionIndex::default() })
        })
    }

    fn full(
        &self,
        path: &str,
        entry: &RevisionIndex,
        cache: Option<&Engine>,
    ) -> Result<Arc<DependencyInventoryRead>> {
        memo(&entry.full, (), SINGLE_ENTRY, || inventory_of(path, entry, cache))
    }

    fn licensed(
        &self,
        path: &str,
        entry: &RevisionIndex,
        mut read: DependencyInventoryRead,
        installed: bool,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<DependencyInventoryRead> {
        read.notices.extend(local_licenses(&mut read.inventory, checkpoint)?);
        let lockfiles = self.documents(
            path,
            entry,
            read.inventory
                .nodes
                .iter()
                .filter(|node| node.identity.ecosystem == Ecosystem::Npm)
                .filter_map(|node| node.lockfile.clone()),
        )?;
        read.notices.extend(apply_lockfile_licenses(&mut read.inventory, &lockfiles));
        if !read.inventory.nodes.iter().any(awaits_installed_license)
            || !git_engine::resolve_revision(path, CHECKED_OUT).is_ok_and(|head| head == entry.oid)
        {
            return Ok(read);
        }
        let root = git_engine::discover_repository_root(Path::new(path), false)?;
        let mut hasher = DefaultHasher::new();
        lockfiles.hash(&mut hasher);
        let locks = hasher.finish();
        let known =
            locked(&self.installed)?.get(&root).filter(|known| known.locks == locks).cloned();
        let known = match known {
            Some(known) => known,
            None if installed => {
                let mut pending = read.inventory.clone();
                pending.nodes.retain(awaits_installed_license);
                let notice = local_node_licenses(&mut pending, &root, checkpoint)?;
                let licenses = pending
                    .nodes
                    .iter()
                    .filter_map(|node| Some((license_key(node)?, node.license.clone()?)))
                    .collect();
                let found = Arc::new(InstalledLicenses { locks, licenses, notice });
                if !found.licenses.is_empty() || found.notice.is_some() {
                    locked(&self.installed)?.insert(root, Arc::clone(&found));
                }
                found
            }
            None => return Ok(read),
        };
        for node in read.inventory.nodes.iter_mut().filter(|node| node.license.is_none()) {
            node.license = license_key(node).and_then(|key| known.licenses.get(&key).cloned());
        }
        read.notices.extend(known.notice.clone());
        Ok(read)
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
        let read = self.full(path, entry, cache)?;
        let (state, changed) = &entry.usages;
        let mut current = locked(state)?;
        let mut partial = loop {
            match std::mem::replace(&mut *current, UsageState::Running) {
                UsageState::Done(scan) => {
                    *current = UsageState::Done(Arc::clone(&scan));
                    return Ok(scan);
                }
                UsageState::Partial(partial) => break partial,
                UsageState::Pending => {
                    let identities = read
                        .direct
                        .iter()
                        .map(|row| &row.identity)
                        .chain(read.inventory.nodes.iter().map(|node| &node.identity));
                    break UsageScan::of(
                        UsageIndex::new(identities, MAX_USAGES).declared_by(declarations_of(&read)),
                    );
                }
                UsageState::Running => {
                    checkpoint()?;
                    current = changed.wait_timeout(current, USAGE_WAIT_TICK).map_err(poisoned)?.0;
                }
            }
        };
        drop(current);
        if let Err(error) = partial.run(path, Some(&entry.oid), &[], checkpoint) {
            *locked(state)? = UsageState::Partial(partial);
            changed.notify_all();
            return Err(error);
        }
        let scan = Arc::new(partial);
        *locked(state)? = UsageState::Done(Arc::clone(&scan));
        changed.notify_all();
        Ok(scan)
    }
}

fn poisoned<T>(_: T) -> Error {
    Error::Ipc { detail: DEPENDENCY_INDEX_POISONED.to_owned() }
}

fn locked<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(poisoned)
}

fn memo<K: PartialEq, T>(
    slot: &Bounded<K, T>,
    key: K,
    capacity: usize,
    build: impl FnOnce() -> Result<T>,
) -> Result<Arc<T>> {
    let cell = {
        let mut entries = locked(slot)?;
        match entries.iter().find(|(known, _)| *known == key) {
            Some((_, cell)) => Arc::clone(cell),
            None => {
                let cell = Cell::default();
                entries.push_front((key, Arc::clone(&cell)));
                entries.truncate(capacity);
                cell
            }
        }
    };
    let mut built = locked(&cell)?;
    if let Some(found) = built.as_ref() {
        return Ok(Arc::clone(found));
    }
    let found = Arc::new(build()?);
    *built = Some(Arc::clone(&found));
    Ok(found)
}

fn scoped(read: &DependencyInventoryRead, ecosystems: &[Ecosystem]) -> DependencyInventoryRead {
    let manifest_in_scope = |manifest: &str| {
        let name = manifest.rsplit(PATH_SEPARATOR).next();
        name.is_some_and(|name| ecosystems.iter().any(|ecosystem| ecosystem.owns_file(name)))
    };
    let mut scoped = read.clone();
    scoped.inventory.ecosystems =
        ecosystems.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    scoped.inventory.nodes.retain(|node| ecosystems.contains(&node.identity.ecosystem));
    scoped.direct.retain(|row| ecosystems.contains(&row.identity.ecosystem));
    scoped.notices.retain(|notice| notice_manifest(notice).is_none_or(manifest_in_scope));
    scoped
}

fn notice_manifest(notice: &DependencyNotice) -> Option<&str> {
    match notice {
        DependencyNotice::AmbiguousLockfiles { manifest, .. }
        | DependencyNotice::UnreadableLockfile { manifest, .. }
        | DependencyNotice::UnreadableManifest { manifest, .. } => Some(manifest),
        DependencyNotice::UnreadableLicenses { .. }
        | DependencyNotice::UnreadableLicenseRules { .. } => None,
    }
}

pub fn stored_inventory(
    path: &str,
    revision: &str,
    ecosystems: &[Ecosystem],
    cache: &Engine,
) -> Result<Option<DependencyInventoryRead>> {
    let read = (|| {
        let repository = git_engine::repository_identity(path)?.to_string_lossy().into_owned();
        let oid = git_engine::resolve_revision(path, revision)?;
        let stored = store::latest_dependency_inventory(cache, &repository, &oid, ecosystems)?;
        Ok(stored.map(|read| scoped(&read, ecosystems)))
    })();
    settle(read, |_| None)
}

pub fn read_inventory(
    path: &str,
    revision: &DependencyRevision,
    ecosystems: &[Ecosystem],
    cache: Option<&Engine>,
    index: &DependencyIndex,
    installed: bool,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyInventoryOutcome> {
    let read =
        (|| {
            *locked(&index.searched.0)? = ecosystems.to_vec();
            let entry = index.revision_for(path, revision.as_str(), ecosystems.to_vec())?;
            let full = index.full(path, &entry, cache)?;
            let scope = scoped(&full, ecosystems);
            let mut read = index.licensed(path, &entry, scope, installed, checkpoint)?;
            let sources = index.documents(path, &entry, license_sources().map(str::to_owned))?;
            let nodes = read.inventory.nodes.iter().map(|node| {
                (&node.identity, node.resolved_version.as_str(), node.license.as_deref())
            });
            let (concerns, failure) = package_concerns(nodes, &sources);
            read.license_concerns = concerns;
            read.notices.extend(failure.map(|error| DependencyNotice::UnreadableLicenseRules {
                detail: error.to_string(),
            }));
            Ok(DependencyInventoryOutcome::Ready(read))
        })();
    settle(read, |reason| DependencyInventoryOutcome::Unavailable { reason })
}

fn local_licenses(
    inventory: &mut DependencyInventory,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<DependencyNotice>> {
    cargo_home().map_or(Ok(None), |home| local_cargo_licenses(inventory, &home, checkpoint))
}

pub fn local_insight_licenses(
    rows: &mut [DependencyInsight],
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<DependencyNotice>> {
    cargo_home().map_or(Ok(None), |home| local_cargo_row_licenses(rows, &home, checkpoint))
}

fn cargo_home() -> Option<std::path::PathBuf> {
    match (std::env::var_os("CARGO_HOME"), std::env::var_os("HOME")) {
        (Some(home), _) if !home.is_empty() => Some(std::path::PathBuf::from(home)),
        (_, Some(home)) if !home.is_empty() => Some(std::path::PathBuf::from(home).join(".cargo")),
        _ => None,
    }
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
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyTreeView> {
    let entry = index.revision(path, revision.as_str())?;
    let full = index.full(path, &entry, cache)?;
    let read = index.licensed(path, &entry, (*full).clone(), true, checkpoint)?;
    for notice in &read.notices {
        if matches!(notice, DependencyNotice::UnreadableLicenses { .. }) {
            tracing::warn!(?notice, "local licenses unavailable");
        }
    }
    let mut inventory = read.inventory;
    inventory.nodes.retain(|node| node.manifest == manifest);
    let lockfiles = index.documents(
        path,
        &entry,
        inventory.nodes.iter().filter_map(|node| node.lockfile.clone()),
    )?;
    dependency_insights::tree::dependency_tree(&inventory, manifest, &lockfiles)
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
    let direct = read.direct.iter().find(|row| {
        same_declaration(&row.identity, identity)
            && identity.version.as_deref().is_none_or(|wanted| {
                row.resolved.as_ref().is_some_and(|resolved| resolved.version == wanted)
            })
    });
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
        let select = self.index.selector();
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
}

fn package_scan(
    path: &str,
    revision: Option<&str>,
    pathspecs: &[String],
    identity: &DependencyIdentity,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<UsageScan> {
    let index = UsageIndex::new([identity], MAX_USAGES);
    if let Some(error) = index.unmatchable(identity) {
        return Err(error.clone());
    }
    let mut scan = UsageScan::of(index);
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

fn declarations_of(read: &DependencyInventoryRead) -> Declarations {
    let mut declarations = Declarations::default();
    for row in &read.direct {
        let version = row.resolved.as_ref().map(|resolved| resolved.version.as_str());
        declarations.add(&row.identity, version);
    }
    declarations
}

pub fn read_usages(
    path: &str,
    query: &DependencyUsageQuery,
    cache: Option<&Engine>,
    index: &DependencyIndex,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyUsageReport> {
    query.validated()?;
    let mut version = query.identity.version.clone();
    let scan = match query.revision.as_deref() {
        Some(revision) => {
            let entry = index.revision(path, revision)?;
            let read = index.full(path, &entry, cache)?;
            let declarations = declarations_of(&read);
            version = version.or(declarations.version_of(&query.identity).map(str::to_owned));
            if declarations.excludes(&query.identity, version.as_deref()) {
                return Ok(DependencyUsageReport { not_declared: true, ..Default::default() });
            }
            if declarations.version_unclear(&query.identity) {
                return Ok(DependencyUsageReport { version_unclear: true, ..Default::default() });
            }
            let shared = index.shared_usages(path, &entry, cache, checkpoint)?;
            if let Some(error) = shared.index.unmatchable(&query.identity) {
                return Err(error.clone());
            }
            shared
        }
        None => Arc::new(package_scan(path, None, &query.roots, &query.identity, checkpoint)?),
    };
    let (hits, slot_over_cap) = scan
        .index
        .usages(&query.identity, version.as_deref())
        .ok_or_else(|| Error::Validation { reason: USAGE_SLOT_MISSING.to_owned() })?;
    let mut usages = Vec::new();
    for hit in hits.into_iter().filter(|hit| within(&hit.path, &query.roots)) {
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
    Ok(DependencyUsageReport {
        usages,
        truncated: scan_over_cap || over_cap,
        not_declared: false,
        version_unclear: false,
        skipped_files: scan.scan.skipped_files,
    })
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
    let now = now_unix()?;
    let releases = [parts[0], shared_types::dependency_insights::NPM_RELEASE_TIMES_CACHE_KEY]
        .into_iter()
        .filter(|kind| *kind == parts[0] || row.identity.ecosystem == Ecosystem::Npm)
        .find_map(|kind| {
            let mut key = parts;
            key[0] = kind;
            store::get_registry_release_cache(database, &key, now, RELEASE_CACHE_MAX_AGE_SECONDS)
                .transpose()
        })
        .transpose()?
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

fn working_documents(path: &str, manifest: &str) -> Result<(Documents, String)> {
    let limit = u64::try_from(MAX_REVISION_BYTES)
        .map_err(|_| Error::Validation { reason: LIMIT_INVALID.to_owned() })?;
    let root = std::path::Path::new(path);
    let names = MANIFEST_NAMES.iter().chain(RELATED_NAMES[..LOCKFILE_NAME_COUNT].iter());
    let mut documents = Documents::new();
    let mut current = None;
    for relative in ancestor_paths(manifest, names) {
        if let Some(text) = git_engine::read_project_file(root, &relative, limit)? {
            if relative == manifest {
                current = Some(text.clone());
            }
            documents.insert(relative, text.into_bytes());
        }
    }
    Ok((documents, current.ok_or_else(|| manifest_unknown(manifest))?))
}

pub fn apply_bump(path: &str, plan: &DependencyBumpPlan) -> Result<usize> {
    let plan = plan.validated()?;
    let manifest = plan.identity.manifest_path.as_str();
    let (documents, current) = working_documents(path, manifest)?;
    let current = current.as_str();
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
    installed: bool,
) -> Result<DependencyInventoryOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::DependencyInventory { revision, ecosystems, installed })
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

pub fn list_documents(
    reader: &RevisionBlobReader<'_>,
    ecosystems: &[Ecosystem],
) -> Result<(RevisionTreeListing, Option<DependencyReadLimit>)> {
    let found: Vec<cell::Cell<usize>> = ecosystems.iter().map(|_| cell::Cell::new(0)).collect();
    let wanted = |name: &str| {
        let mut kept = false;
        for (&ecosystem, count) in ecosystems.iter().zip(&found) {
            if is_document_of(ecosystem, name) {
                count.set(count.get() + 1);
                kept |= count.get() <= document_limit(ecosystem);
            }
        }
        kept
    };
    let limit = ecosystems.iter().map(|&ecosystem| document_limit(ecosystem)).sum();
    let mut merged = reader.list_blob_paths_matching(&wanted, limit)?;
    merged.paths.retain(|path| !is_sbom_file(path) || is_project_sbom(path));
    let complete = merged.truncation == RevisionTreeListingTruncation::Complete;
    let over = ecosystems
        .iter()
        .zip(&found)
        .find(|&(&ecosystem, count)| !complete || count.get() > document_limit(ecosystem));
    let mut cut = over.map(|(&ecosystem, _)| match ecosystem {
        Ecosystem::NuGet
        | Ecosystem::PyPi
        | Ecosystem::Go
        | Ecosystem::Maven
        | Ecosystem::Conan
        | Ecosystem::Vcpkg => DependencyReadLimit::PackageListing,
        Ecosystem::Other => DependencyReadLimit::SbomListing,
        Ecosystem::Npm | Ecosystem::CratesIo => DependencyReadLimit::TreeListing,
    });
    if complete && cut.is_some() {
        merged.truncation = RevisionTreeListingTruncation::MatchesBudgetExceeded;
    }
    if ecosystems.contains(&Ecosystem::PyPi) {
        let (included, complete) =
            included_documents(&merged.paths, |path| reader.read_blob_bytes(path))?;
        merged.paths.extend(included);
        if !complete {
            cut = cut.or(Some(DependencyReadLimit::IncludedFiles));
        }
    }
    Ok((merged, cut))
}

fn inventory_of(
    path: &str,
    entry: &RevisionIndex,
    cache: Option<&Engine>,
) -> Result<DependencyInventoryRead> {
    let (repository_id, oid, ecosystems) =
        (entry.repository.as_str(), entry.oid.as_str(), entry.ecosystems.as_slice());
    let source = RevisionBlobSource::open(path)?;
    let reader = source.revision(oid)?;
    let (listing, cut) = list_documents(&reader, ecosystems)?;
    let identity = documents_identity(&reader, &listing)?;
    if let Some(engine) = cache
        && let Some(cached) =
            store::get_dependency_inventory(engine, repository_id, &identity, oid, ecosystems)?
    {
        store::put_dependency_inventory(engine, repository_id, &identity, ecosystems, &cached)?;
        return Ok(cached);
    }
    let (documents, read_truncated) = read_documents(&reader, listing.paths)?;
    let incomplete = cut.max(read_truncated.then_some(DependencyReadLimit::Documents));
    let LockInventory { inventory: mut computed, direct, notices, .. } =
        inventory_with_direct(documents, ecosystems, oid)?;
    computed.truncated |= incomplete.is_some();
    let read = DependencyInventoryRead {
        inventory: computed,
        direct,
        incomplete,
        notices,
        license_concerns: Vec::new(),
    };
    if let Some(engine) = cache {
        store::put_dependency_inventory(engine, repository_id, &identity, ecosystems, &read)?;
    }
    Ok(read)
}

fn documents_identity(
    reader: &RevisionBlobReader<'_>,
    listing: &RevisionTreeListing,
) -> Result<String> {
    let mut parts = vec![format!("{:?}", listing.truncation)];
    for path in &listing.paths {
        parts.push(path.clone());
        parts.extend(reader.blob_oid(path)?);
    }
    Ok(stable_id(&parts.iter().map(String::as_str).collect::<Vec<_>>()))
}

fn read_documents(
    reader: &RevisionBlobReader<'_>,
    paths: impl IntoIterator<Item = String>,
) -> Result<(Documents, bool)> {
    let mut documents = Documents::new();
    let mut total = 0usize;
    let mut truncated = false;
    for path in paths {
        let sbom = is_sbom_file(&path);
        let bytes = match reader.read_blob_bytes(&path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(Error::Validation { .. }) if !notice_blocks(&path) => {
                UNREADABLE_DEPENDENCY_DOCUMENT.to_vec()
            }
            Err(Error::Validation { .. }) => {
                truncated = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        if sbom {
            documents.insert(path, bytes);
            continue;
        }
        total = total.saturating_add(bytes.len());
        if documents.len() >= MAX_REVISION_DOCUMENTS || total > MAX_REVISION_BYTES {
            return Ok((documents, true));
        }
        documents.insert(path, bytes);
    }
    Ok((documents, truncated))
}

pub fn origin_documents(manifest: &str) -> Vec<String> {
    if is_sbom_file(manifest) {
        return vec![manifest.to_owned()];
    }
    let mut paths = ancestor_paths(manifest, MANIFEST_NAMES.iter().chain(RELATED_NAMES.iter()));
    let file_name = manifest.rsplit(PATH_SEPARATOR).next();
    let own_name = |name: &str| {
        Ecosystem::NuGet.is_manifest(name)
            || Ecosystem::PyPi.is_manifest(name)
            || Ecosystem::Maven.owns_file(name)
    };
    if file_name.is_some_and(own_name) && !paths.iter().any(|path| *path == manifest) {
        paths.push(manifest.to_owned());
    }
    paths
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Direct,
    Transitive,
}

type Blobs = Vec<Option<String>>;
type Sighting = Option<Arc<(HashSet<DependencyIdentity>, bool)>>;

struct OriginSteps {
    ecosystem: Ecosystem,
    paths: Vec<String>,
    manifests: usize,
    steps: Mutex<HashMap<String, Arc<Blobs>>>,
    sightings: Mutex<HashMap<(Kind, Blobs), Sighting>>,
}

fn bounded_insert<K: std::hash::Hash + Eq, T>(
    map: &Mutex<HashMap<K, T>>,
    key: K,
    value: T,
) -> Result<()> {
    let mut entries = locked(map)?;
    if entries.len() >= ORIGIN_STEP_CAPACITY {
        entries.clear();
    }
    entries.insert(key, value);
    Ok(())
}

fn parsed(kind: Kind, documents: Documents, sha: &str, ecosystem: Ecosystem) -> Result<Sighting> {
    let found = match kind {
        Kind::Direct => analyze(&documents, &[ecosystem]).map(|(rows, notices)| {
            (rows.into_iter().map(|row| row.identity).collect(), notices.is_empty())
        }),
        Kind::Transitive => inventory_with_direct(documents, &[ecosystem], sha).map(
            |LockInventory { inventory, omitted, notices, .. }| {
                let identities = inventory
                    .nodes
                    .into_iter()
                    .filter(|node| matches!(node.relation, DependencyRelation::Transitive { .. }))
                    .map(|node| node.identity)
                    .collect();
                (identities, !omitted && notices.is_empty())
            },
        ),
    };
    match found {
        Err(Error::DependencyInsights { .. }) => Ok(None),
        found => found.map(|found| Some(Arc::new(found))),
    }
}

fn seen(sighting: &Sighting, identity: &DependencyIdentity) -> Option<bool> {
    let (identities, conclusive) = sighting.as_deref()?;
    let found = if matches!(identity.ecosystem, Ecosystem::Go | Ecosystem::Maven) {
        UNCOMPARED_SOURCES
            .into_iter()
            .any(|source| identities.contains(&DependencyIdentity { source, ..identity.clone() }))
    } else {
        identities.contains(identity)
    };
    (found || *conclusive).then_some(found)
}

impl OriginSteps {
    fn new(manifest: &str, ecosystem: Ecosystem) -> Self {
        let lockfile = |path: &String| {
            path.rsplit(PATH_SEPARATOR)
                .next()
                .is_some_and(|file| RELATED_NAMES[..LOCKFILE_NAME_COUNT].contains(&file))
        };
        let mut paths = origin_documents(manifest);
        paths.sort_by_key(lockfile);
        let manifests = paths.iter().filter(|path| !lockfile(path)).count();
        Self { ecosystem, paths, manifests, steps: Mutex::default(), sightings: Mutex::default() }
    }

    fn step(&self, sha: &str, source: &RevisionBlobSource) -> Result<Arc<Blobs>> {
        if let Some(step) = locked(&self.steps)?.get(sha) {
            return Ok(Arc::clone(step));
        }
        let reader = source.revision(sha)?;
        let blobs: Blobs =
            self.paths.iter().map(|path| reader.blob_oid(path)).collect::<Result<_>>()?;
        let step = Arc::new(blobs);
        bounded_insert(&self.steps, sha.to_owned(), Arc::clone(&step))?;
        Ok(step)
    }

    fn sighting(
        &self,
        kind: Kind,
        sha: &str,
        blobs: &Blobs,
        source: &RevisionBlobSource,
    ) -> Result<Sighting> {
        let locks = kind == Kind::Transitive || self.ecosystem != Ecosystem::CratesIo;
        let used = if locks { self.paths.len() } else { self.manifests };
        let key = (kind, blobs[..used].to_vec());
        if let Some(found) = locked(&self.sightings)?.get(&key) {
            return Ok(found.clone());
        }
        let (documents, truncated) =
            read_documents(&source.revision(sha)?, self.paths[..used].to_vec())?;
        let found = if truncated { None } else { parsed(kind, documents, sha, self.ecosystem)? };
        bounded_insert(&self.sightings, key, found.clone())?;
        Ok(found)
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
    let window = memo(&entry.window, (), SINGLE_ENTRY, || {
        git_engine::first_parent_window(path, &entry.oid, ORIGIN_WALK_COMMIT_CAP)
    })?;
    let key = (entry.repository.clone(), manifest.to_owned(), identity.ecosystem);
    let origin = memo(&index.origins, key, ORIGIN_WALK_CAPACITY, || {
        Ok(OriginSteps::new(manifest, identity.ecosystem))
    })?;
    let source = RevisionBlobSource::open(path)?;
    let mut introduced = None;
    let mut window_truncated = window.truncated;
    let mut kind = None;
    for commit in &window.commits {
        checkpoint()?;
        let step = origin.step(&commit.sha, &source)?;
        let candidates = match kind {
            Some(kind) => vec![kind],
            None => vec![Kind::Direct, Kind::Transitive],
        };
        let mut verdict = Some(false);
        for candidate in candidates {
            let found = seen(&origin.sighting(candidate, &commit.sha, &step, &source)?, identity);
            if found == Some(true) {
                kind = Some(candidate);
                verdict = found;
                break;
            }
            verdict = verdict.and(found);
        }
        match verdict {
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
