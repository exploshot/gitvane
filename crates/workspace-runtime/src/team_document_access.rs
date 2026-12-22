use shared_errors::{Result, TeamDocumentRejection};
use store::{ForeignOwner, SqlStore};
use team_docs::rejected;

use crate::team_thread_mirror::names_thread_document;

pub(crate) fn require_held_document(
    store: &SqlStore,
    common: &str,
    trust_scope: &str,
    document: &str,
) -> Result<()> {
    let held = match store::team_document_repository(store, document)? {
        Some(owner) => owner == trust_scope,
        None => store::linked_pull_requests(store, common)?
            .is_some_and(|linked| names_thread_document(&linked, document)),
    };
    if held { Ok(()) } else { Err(rejected(TeamDocumentRejection::DocumentMismatch)) }
}

pub(crate) fn require_claimable_document(
    store: &SqlStore,
    document: &str,
    trust_scope: &str,
    take_ownership: bool,
) -> Result<()> {
    let foreign =
        store::team_document_repository(store, document)?.is_some_and(|owner| owner != trust_scope);
    if foreign && !take_ownership {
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
