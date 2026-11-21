use std::collections::BTreeMap;

use dependency_insights::inventory::inventory;
use dependency_insights::revision::analyze;
use shared_errors::{Error, Result};
use shared_types::{
    DependencyIdentity, DependencyInventory, DependencyInventoryOutcome, DependencyOrigin,
    DependencyOriginOutcome, DependencyRevision, DependencyUnavailable, Ecosystem,
    FileHistoryEntry,
};
use store::engine::Engine;

pub const ORIGIN_WALK_COMMIT_CAP: usize = 2_000;
const SIBLING_LOCKFILES: [&str; 4] =
    ["Cargo.lock", "package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml"];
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

fn settle<T>(result: Result<T>, unavailable: impl FnOnce(DependencyUnavailable) -> T) -> Result<T> {
    match result {
        Err(error) => classify(&error).map(unavailable).ok_or(error),
        ready => ready,
    }
}

fn classify(error: &Error) -> Option<DependencyUnavailable> {
    match error {
        error if error.is_repository_unavailable() => Some(DependencyUnavailable::Repository),
        Error::Git { .. } | Error::Repo { .. } => Some(DependencyUnavailable::Repository),
        Error::RevisionNotFound { .. }
        | Error::RevisionInvalid { .. }
        | Error::RevisionAmbiguous { .. } => Some(DependencyUnavailable::Revision),
        Error::RevisionFileNotFound { .. } => Some(DependencyUnavailable::Path),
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
) -> Result<DependencyInventory> {
    let oid = resolve(path, revision)?;
    let repository_id = git_engine::repository_identity(path)?.to_string_lossy().into_owned();
    if let Some(engine) = cache
        && let Some(cached) =
            store::get_dependency_inventory(engine, &repository_id, &oid, ecosystems)?
    {
        return Ok(cached);
    }
    let documents = crate::local_checks::review_documents(path, &oid)?;
    let computed = inventory(documents, ecosystems, &oid)?;
    if let Some(engine) = cache {
        store::put_dependency_inventory(engine, &repository_id, &oid, ecosystems, &computed)?;
    }
    Ok(computed)
}

fn origin_at(
    path: &str,
    revision: &DependencyRevision,
    manifest: &str,
    identity: &DependencyIdentity,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<DependencyOriginOutcome> {
    let head = resolve(path, revision)?;
    let directory = manifest.rsplit_once('/').map_or("", |(directory, _)| directory);
    let documents = std::iter::once(manifest.to_owned())
        .chain(SIBLING_LOCKFILES.iter().map(|name| sibling(directory, name)))
        .collect::<Vec<_>>();
    let mut entries: Vec<FileHistoryEntry> = Vec::new();
    for document in &documents {
        for entry in
            git_engine::file_history_with_index(path, document, Some(&head), None, checkpoint)?
        {
            if !entries.iter().any(|known| known.sha == entry.sha) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp));
    let mut introduced = None;
    let mut ended_by_absence = false;
    for entry in entries.iter().take(ORIGIN_WALK_COMMIT_CAP) {
        checkpoint()?;
        if !appears(path, &documents, &entry.sha, identity)? {
            ended_by_absence = true;
            break;
        }
        introduced = Some(entry);
    }
    let Some(entry) = introduced else {
        return Ok(DependencyOriginOutcome::Absent);
    };
    Ok(DependencyOriginOutcome::Found(DependencyOrigin {
        identity: identity.clone(),
        commit_oid: entry.sha.clone(),
        summary: entry.summary.clone(),
        author_time: u64::try_from(entry.timestamp)
            .map_err(|_| Error::Validation { reason: ORIGIN_TIMESTAMP_INVALID.to_owned() })?,
        truncated: !ended_by_absence && entries.len() > ORIGIN_WALK_COMMIT_CAP,
    }))
}

fn sibling(directory: &str, name: &str) -> String {
    if directory.is_empty() { name.to_owned() } else { format!("{directory}/{name}") }
}

fn appears(
    path: &str,
    documents: &[String],
    sha: &str,
    identity: &DependencyIdentity,
) -> Result<bool> {
    let mut contents = BTreeMap::new();
    for document in documents {
        match git_engine::file_at_revision(path, sha, document) {
            Ok(bytes) => {
                contents.insert(document.clone(), bytes);
            }
            Err(Error::RevisionFileNotFound { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    let ecosystems = [identity.ecosystem];
    if analyze(&contents, &ecosystems)?.iter().any(|row| row.identity == *identity) {
        return Ok(true);
    }
    Ok(inventory(contents, &ecosystems, sha)?.nodes.iter().any(|node| node.identity == *identity))
}
