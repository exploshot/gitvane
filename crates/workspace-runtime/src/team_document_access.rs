use shared_errors::{Error, Result, TeamDocumentRejection};
use store::{DocumentHolding, ForeignOwner, SqlStore};
use team_docs::{TeamDocumentKind, rejected};

use crate::team_thread_mirror::names_thread_document;

pub(crate) fn require_held_document(
    store: &SqlStore,
    common: &str,
    trust_scope: &str,
    document: &str,
) -> Result<()> {
    let held = match store::team_document_holding(store, document, trust_scope)? {
        DocumentHolding::Held => true,
        DocumentHolding::Elsewhere => false,
        DocumentHolding::Unowned => store::linked_pull_requests(store, common)?
            .is_some_and(|linked| names_thread_document(&linked, document)),
    };
    if held { Ok(()) } else { Err(rejected(TeamDocumentRejection::DocumentMismatch)) }
}

pub(crate) fn require_git_publishing(store: &SqlStore, repository: &str) -> Result<()> {
    match store::git_publishing_refusal(store, repository)? {
        Some(reason) => Err(Error::RelaySpace { reason }),
        None => Ok(()),
    }
}

pub(crate) fn require_claimable_document(
    store: &SqlStore,
    document: &str,
    trust_scope: &str,
    take_ownership: bool,
) -> Result<()> {
    if take_ownership {
        return match store::team_document_repository(store, document)? {
            Some(holder) if holder != trust_scope => require_git_publishing(store, &holder),
            Some(_) | None => Ok(()),
        };
    }
    let foreign = match store::team_document_holding(store, document, trust_scope)? {
        DocumentHolding::Held => false,
        DocumentHolding::Elsewhere => true,
        DocumentHolding::Unowned => {
            matches!(
                TeamDocumentKind::for_document(document),
                Some(
                    TeamDocumentKind::Threads
                        | TeamDocumentKind::ReviewState
                        | TeamDocumentKind::CodeNotes
                )
            ) && !store::list_team_changes(store, document)?.is_empty()
        }
    };
    if foreign {
        return Err(rejected(TeamDocumentRejection::OwnedElsewhere));
    }
    Ok(())
}

pub(crate) fn claim_document(
    store: &SqlStore,
    document: &str,
    trust_scope: &str,
    take_ownership: bool,
) -> Result<()> {
    let foreign = if take_ownership { ForeignOwner::Replace } else { ForeignOwner::Keep };
    if store::claim_team_document(store, document, trust_scope, foreign)? {
        Ok(())
    } else {
        Err(rejected(TeamDocumentRejection::OwnedElsewhere))
    }
}
