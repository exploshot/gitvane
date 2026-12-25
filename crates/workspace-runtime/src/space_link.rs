use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;
use shared_errors::{Error, LocalReviewRefusal, RelaySpaceError, Result};
use shared_types::RefKind;
use store::{
    DocumentHolding, DurableGrantee, ForeignOwner, SqlStore, StoredSpaceDocument, StoredSpaceLink,
};
use team_docs::{DocumentIdentity, SpaceId, TeamDocumentKind, refuse};

use crate::branch_review::{LOCAL_PULL_REQUEST_SCOPE_PREFIX, MAX_BRANCH_BYTES};
use crate::team_identity::trust_scope_at;

const HEAD: &str = "HEAD";
pub(crate) const CODE_NOTES_SCOPE: &str = "repository";
const REMOTE_SEPARATOR: char = '/';
pub(crate) const SHARED_KINDS: [TeamDocumentKind; 2] =
    [TeamDocumentKind::Threads, TeamDocumentKind::ReviewState];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkOutcome {
    pub linked: bool,
    pub same_root: Vec<String>,
    pub unknown_root: Vec<String>,
    pub documents: usize,
    pub notes_elsewhere: bool,
}

pub fn link(
    store: &SqlStore,
    path: &str,
    space: SpaceId,
    clones_confirmed: bool,
    moves_from: Option<SpaceId>,
) -> Result<LinkOutcome> {
    if store::get_space(store, space.as_bytes())?.is_none() {
        return Err(refuse(RelaySpaceError::NotStored));
    }
    let repository = trust_scope_at(store, path)?;
    let root = git_engine::first_parent_root(path, HEAD)?;
    let mut outcome = LinkOutcome::default();
    for clone in known_repositories(store)? {
        if matches!(Path::new(&clone).try_exists(), Ok(false)) {
            continue;
        }
        match shares_root(store, &clone, &repository, &root) {
            Ok(true) => outcome.same_root.push(clone),
            Ok(false) | Err(Error::RepositoryNotFound { .. }) => {}
            Err(_) => outcome.unknown_root.push(clone),
        }
    }
    let related = !outcome.same_root.is_empty() || !outcome.unknown_root.is_empty();
    if related && !clones_confirmed {
        return Ok(outcome);
    }
    let link = StoredSpaceLink { root, space: *space.as_bytes() };
    let moves_from = moves_from.as_ref().map(SpaceId::as_bytes);
    store::link_space_repository(store, &repository, &link, moves_from)?;
    outcome.documents = register_documents(store, path, &repository, None)?;
    outcome.notes_elsewhere = !register_code_notes(store, &repository, &link)?;
    outcome.linked = true;
    Ok(outcome)
}

fn register_code_notes(store: &SqlStore, repository: &str, link: &StoredSpaceLink) -> Result<bool> {
    let document =
        DocumentIdentity::new(&link.root, TeamDocumentKind::CodeNotes, CODE_NOTES_SCOPE)?;
    let name = document.name();
    let owned = store::claim_team_document(store, &name, repository, ForeignOwner::Keep)?;
    if owned {
        let root = link.root.clone();
        let scope = CODE_NOTES_SCOPE.to_owned();
        let shared = StoredSpaceDocument { name, root, scope };
        store::register_linked_document(store, repository, &shared)?;
    }
    Ok(owned)
}

pub fn allow_git_publishing(store: &SqlStore, path: &str) -> Result<()> {
    store::allow_git_publishing(store, &trust_scope_at(store, path)?)
}

fn known_repositories(store: &SqlStore) -> Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    for grantee in [DurableGrantee::Gui, DurableGrantee::Cli] {
        let grants = store::load_authorized_repositories(store, grantee)?.grants;
        paths.extend(grants.into_iter().map(|grant| grant.canonical_path));
    }
    Ok(paths)
}

fn shares_root(store: &SqlStore, path: &str, repository: &str, root: &str) -> Result<bool> {
    Ok(trust_scope_at(store, path)? != repository
        && git_engine::first_parent_root(path, HEAD)? == root)
}

pub(crate) fn register_documents(
    store: &SqlStore,
    path: &str,
    repository: &str,
    only: Option<&str>,
) -> Result<usize> {
    let Some(link) = store::get_space_link(store, repository)? else {
        return Ok(0);
    };
    let known: BTreeSet<String> = store::list_space_documents(store, &link.space)?
        .into_iter()
        .map(|document| document.name)
        .collect();
    if only.is_some_and(|name| known.contains(name)) {
        return Ok(0);
    }
    let mut registered = 0;
    for scope in review_scopes(store, path)? {
        for kind in SHARED_KINDS {
            let name = DocumentIdentity::new(&link.root, kind, &scope)?.name();
            if only.is_some_and(|only| only != name)
                || store::team_document_holding(store, &name, repository)? != DocumentHolding::Held
            {
                continue;
            }
            let document =
                StoredSpaceDocument { name, root: link.root.clone(), scope: scope.clone() };
            store::register_linked_document(store, repository, &document)?;
            registered += 1;
        }
    }
    Ok(registered)
}

pub(crate) fn review_scopes(store: &SqlStore, path: &str) -> Result<BTreeSet<String>> {
    let mut scopes: BTreeSet<String> = store::reviewed_branches(store)?.into_iter().collect();
    for branch in git_engine::list_branch_refs(path)? {
        let name = match (branch.kind, &branch.remote_name) {
            (RefKind::LocalBranch, _) => Some(branch.name.as_str()),
            (RefKind::RemoteBranch, Some(remote)) => branch
                .name
                .strip_prefix(remote.as_str())
                .and_then(|rest| rest.strip_prefix(REMOTE_SEPARATOR)),
            _ => None,
        };
        scopes.extend(name.map(str::to_owned));
    }
    scopes.retain(|branch| !branch.is_empty() && branch.len() <= MAX_BRANCH_BYTES);
    match git_engine::list_local_pull_requests(path)? {
        git_engine::ListLocalPullRequestsOutcome::Listed(records) => {
            scopes.extend(
                records.iter().map(|record| {
                    format!("{LOCAL_PULL_REQUEST_SCOPE_PREFIX}{}", record.id.as_str())
                }),
            );
            Ok(scopes)
        }
        git_engine::ListLocalPullRequestsOutcome::Refused(reason) => {
            Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::from(&reason) })
        }
    }
}
