use std::collections::BTreeMap;
use std::future::Future;

use dependency_insights::inventory::{LockInventory, inventory_with_direct};
use dependency_insights::revision::{
    MANIFEST_NAMES, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, RELATED_NAMES, analyze,
};
use git_engine::{RevisionBlobReader, RevisionBlobSource, RevisionTreeListingTruncation};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    BumpTarget, DependencyBumpPlan, DependencyIdentity, DependencyInventoryOutcome,
    DependencyInventoryRead, DependencyLocations, DependencyOrigin, DependencyOriginOutcome,
    DependencyPath, DependencyReadLimit, DependencyRelation, DependencyRevision,
    DependencyTreeView, DependencyUnavailable, DependencyUsageQuery, DependencyUsageReport,
    Ecosystem,
};
use store::engine::Engine;

use crate::reads::{ReadOperation, ReadResult};

type Documents = BTreeMap<String, Vec<u8>>;

pub const ORIGIN_WALK_COMMIT_CAP: usize = 2_000;
const TREE_ACTION: &str = "dependency_tree";
const PATHS_ACTION: &str = "dependency_paths";
const LOCATIONS_ACTION: &str = "dependency_locations";
const USAGES_ACTION: &str = "dependency_usages";
const BUMP_PLAN_ACTION: &str = "dependency_bump_plan";
const BUMP_WRITE_ACTION: &str = "write_dependency_bump";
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

fn unavailable_action(action: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ActionNotAvailable { action: action.to_owned() },
    }
}

pub fn read_tree(
    _path: &str,
    _revision: &DependencyRevision,
    _manifest: &str,
) -> Result<DependencyTreeView> {
    Err(unavailable_action(TREE_ACTION))
}

pub fn read_paths(
    _path: &str,
    _revision: &DependencyRevision,
    _identity: &DependencyIdentity,
) -> Result<Vec<DependencyPath>> {
    Err(unavailable_action(PATHS_ACTION))
}

pub fn read_locations(
    _path: &str,
    _revision: &DependencyRevision,
    _identity: &DependencyIdentity,
) -> Result<DependencyLocations> {
    Err(unavailable_action(LOCATIONS_ACTION))
}

pub fn read_usages(
    _path: &str,
    _query: &DependencyUsageQuery,
    _checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyUsageReport> {
    Err(unavailable_action(USAGES_ACTION))
}

pub fn read_bump_plan(
    _path: &str,
    _revision: &DependencyRevision,
    _identity: &DependencyIdentity,
    _target: &BumpTarget,
) -> Result<DependencyBumpPlan> {
    Err(unavailable_action(BUMP_PLAN_ACTION))
}

pub fn apply_bump(_path: &str, plan: &DependencyBumpPlan) -> Result<usize> {
    plan.validated()?;
    Err(unavailable_action(BUMP_WRITE_ACTION))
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
