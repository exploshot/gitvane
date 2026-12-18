use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::{SystemTime, UNIX_EPOCH};

use dependency_insights::bump::{plan_bump, transitive_refusal};
use dependency_insights::inventory::{LockInventory, inventory_with_direct};
use dependency_insights::locate::{lockfile_location, span_location};
use dependency_insights::revision::{
    MANIFEST_NAMES, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, RELATED_NAMES, analyze,
};
use dependency_insights::usage::UsageMatcher;
use git_engine::{RevisionBlobReader, RevisionBlobSource, RevisionTreeListingTruncation};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::MAX_USAGES;
use shared_types::dependency_insights::RELEASE_CACHE_MAX_AGE_SECONDS;
use shared_types::{
    BumpTarget, DEPENDENCY_ECOSYSTEMS, DependencyBumpPlan, DependencyIdentity, DependencyInsight,
    DependencyInventoryOutcome, DependencyInventoryRead, DependencyLocations, DependencyOrigin,
    DependencyOriginOutcome, DependencyPath, DependencyReadLimit, DependencyRelation,
    DependencyRevision, DependencyTreeView, DependencyUnavailable, DependencyUsage,
    DependencyUsageQuery, DependencyUsageReport, Ecosystem,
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

pub fn read_inventory(
    path: &str,
    revision: &DependencyRevision,
    ecosystems: &[Ecosystem],
    cache: Option<&Engine>,
) -> Result<DependencyInventoryOutcome> {
    settle(
        inventory_at(path, revision, ecosystems, cache).map(DependencyInventoryOutcome::Ready),
        |reason| DependencyInventoryOutcome::Unavailable { reason },
    )
}

pub fn read_origin(
    path: &str,
    revision: &DependencyRevision,
    manifest: &str,
    identity: &DependencyIdentity,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyOriginOutcome> {
    settle(origin_at(path, revision, manifest, identity, checkpoint), |reason| {
        DependencyOriginOutcome::Unavailable { reason }
    })
}

fn read_view(
    path: &str,
    revision: &DependencyRevision,
    cache: Option<&Engine>,
) -> Result<DependencyInventoryRead> {
    inventory_at(path, revision, &DEPENDENCY_ECOSYSTEMS, cache)
}

fn revision_documents(
    path: &str,
    revision: &DependencyRevision,
    wanted: impl IntoIterator<Item = String>,
) -> Result<Documents> {
    let oid = resolve(path, revision)?;
    let source = RevisionBlobSource::open(path)?;
    let reader = source.revision(&oid)?;
    let (documents, truncated) = read_documents(&reader, wanted)?;
    if truncated {
        return Err(Error::Validation { reason: DOCUMENT_UNREADABLE.to_owned() });
    }
    Ok(documents)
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
) -> Result<DependencyTreeView> {
    let read = read_view(path, revision, cache)?;
    let lockfiles = revision_documents(
        path,
        revision,
        read.inventory
            .nodes
            .iter()
            .filter(|node| node.manifest == manifest)
            .filter_map(|node| node.lockfile.clone())
            .collect::<BTreeSet<_>>(),
    )?;
    dependency_insights::tree::dependency_tree(&read.inventory, manifest, &lockfiles)
}

pub fn read_paths(
    path: &str,
    revision: &DependencyRevision,
    identity: &DependencyIdentity,
    cache: Option<&Engine>,
) -> Result<Vec<DependencyPath>> {
    let read = read_view(path, revision, cache)?;
    dependency_insights::tree::dependency_paths(&read.inventory, identity)
}

pub fn read_locations(
    path: &str,
    revision: &DependencyRevision,
    identity: &DependencyIdentity,
    cache: Option<&Engine>,
) -> Result<DependencyLocations> {
    let read = read_view(path, revision, cache)?;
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
                let documents = revision_documents(path, revision, [lockfile.clone()])?;
                documents
                    .get(&lockfile)
                    .and_then(|bytes| lockfile_location(&lockfile, bytes, &name, &version))
            }
        },
        _ => None,
    };
    Ok(DependencyLocations { manifest, lockfile: located })
}

pub fn read_usages(
    path: &str,
    query: &DependencyUsageQuery,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyUsageReport> {
    query.validated()?;
    let matcher = UsageMatcher::new(&query.identity)?;
    let pathspecs = UsageMatcher::pathspecs(&query.roots, &query.identity);
    let report = git_engine::grep_tree(
        path,
        matcher.pattern(),
        query.revision.as_deref(),
        &pathspecs,
        checkpoint,
    )?;
    let mut usages = Vec::new();
    for found in &report.matches {
        let Some((column, kind, text)) = matcher.classify(&found.path, &found.text) else {
            continue;
        };
        let line = u32::try_from(found.line)
            .map_err(|_| Error::Validation { reason: USAGE_LINE_INVALID.to_owned() })?;
        usages.push(DependencyUsage { path: found.path.clone(), line, column, text, kind });
    }
    let over_cap = usages.len() > MAX_USAGES;
    usages.truncate(MAX_USAGES);
    if report.truncated && usages.is_empty() {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::UsageScanOverCap {
                limit: u64::try_from(git_engine::MAX_GREP_MATCHES)
                    .map_err(|_| Error::Validation { reason: USAGE_LINE_INVALID.to_owned() })?,
            },
        });
    }
    Ok(DependencyUsageReport { usages, truncated: report.truncated || over_cap })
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
) -> Result<DependencyBumpPlan> {
    let read = read_view(path, revision, cache)?;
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
    let documents = revision_documents(path, revision, [identity.manifest_path.clone()])?;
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
    let mut directories = vec![String::new()];
    let mut walked = String::new();
    if let Some((parents, _)) = manifest.rsplit_once('/') {
        for part in parents.split('/') {
            walked = if walked.is_empty() { part.to_owned() } else { format!("{walked}/{part}") };
            directories.push(walked.clone());
        }
    }
    let mut documents = Documents::new();
    for directory in directories {
        for name in MANIFEST_NAMES.iter().chain(RELATED_NAMES[..LOCKFILE_NAME_COUNT].iter()) {
            let relative = if directory.is_empty() {
                (*name).to_owned()
            } else {
                format!("{directory}/{name}")
            };
            if let Some(text) = git_engine::read_project_file(root, &relative, limit)? {
                documents.insert(relative, text.into_bytes());
            }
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

fn resolve(path: &str, revision: &DependencyRevision) -> Result<String> {
    git_engine::resolve_revision(path, revision.as_str()).map_err(|error| match error {
        Error::Validation { .. } => {
            Error::RevisionInvalid { revision: revision.as_str().to_owned() }
        }
        error => error,
    })
}

fn inventory_at(
    path: &str,
    revision: &DependencyRevision,
    ecosystems: &[Ecosystem],
    cache: Option<&Engine>,
) -> Result<DependencyInventoryRead> {
    let oid = resolve(path, revision)?;
    let repository_id = git_engine::repository_identity(path)?.to_string_lossy().into_owned();
    if let Some(engine) = cache
        && let Some(cached) =
            store::get_dependency_inventory(engine, &repository_id, &oid, ecosystems)?
    {
        return Ok(cached);
    }
    let source = RevisionBlobSource::open(path)?;
    let reader = source.revision(&oid)?;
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
        inventory_with_direct(documents, ecosystems, &oid)?;
    computed.truncated |= incomplete.is_some();
    let read = DependencyInventoryRead { inventory: computed, direct, incomplete, notices };
    if let Some(engine) = cache {
        store::put_dependency_inventory(engine, &repository_id, &oid, ecosystems, &read)?;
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
            MANIFEST_NAMES.iter().chain(RELATED_NAMES.iter()).map(move |name| {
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

fn present_direct(documents: &Documents, identity: &DependencyIdentity) -> Result<Option<bool>> {
    let (rows, notices) = analyze(documents, &[identity.ecosystem])?;
    let found = rows.iter().any(|row| row.identity == *identity);
    Ok((found || notices.is_empty()).then_some(found))
}

fn present_transitive(
    documents: &Documents,
    sha: &str,
    identity: &DependencyIdentity,
) -> Result<Option<bool>> {
    let LockInventory { inventory: graph, omitted, notices, .. } =
        inventory_with_direct(documents.clone(), &[identity.ecosystem], sha)?;
    let found = graph.nodes.iter().any(|node| {
        node.identity == *identity && matches!(node.relation, DependencyRelation::Transitive { .. })
    });
    Ok((found || !(omitted || !notices.is_empty())).then_some(found))
}

fn presence(
    documents: &Documents,
    sha: &str,
    identity: &DependencyIdentity,
    kind: &mut Option<Kind>,
) -> Result<Option<bool>> {
    let present = match *kind {
        Some(Kind::Direct) => present_direct(documents, identity),
        Some(Kind::Transitive) => present_transitive(documents, sha, identity),
        None => present_direct(documents, identity).and_then(|direct| {
            if direct == Some(true) {
                *kind = Some(Kind::Direct);
                return Ok(direct);
            }
            let found = present_transitive(documents, sha, identity)?;
            if found == Some(true) {
                *kind = Some(Kind::Transitive);
                return Ok(found);
            }
            Ok(direct.and(found))
        }),
    };
    match present {
        Err(Error::DependencyInsights { .. }) => Ok(None),
        other => other,
    }
}

fn origin_at(
    path: &str,
    revision: &DependencyRevision,
    manifest: &str,
    identity: &DependencyIdentity,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyOriginOutcome> {
    let head = resolve(path, revision)?;
    let window = git_engine::first_parent_window(path, &head, ORIGIN_WALK_COMMIT_CAP)?;
    let source = RevisionBlobSource::open(path)?;
    let paths = origin_documents(manifest);
    let mut introduced = None;
    let mut window_truncated = window.truncated;
    let mut kind = None;
    let mut previous: Option<(Documents, Option<bool>)> = None;
    for commit in &window.commits {
        checkpoint()?;
        let reader = source.revision(&commit.sha)?;
        let (documents, read_truncated) = read_documents(&reader, paths.iter().cloned())?;
        let verdict = match &previous {
            Some((known, verdict)) if *known == documents => *verdict,
            _ if read_truncated => None,
            _ => presence(&documents, &commit.sha, identity, &mut kind)?,
        };
        previous = Some((documents, verdict));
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
