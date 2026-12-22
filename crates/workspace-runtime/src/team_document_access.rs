use shared_errors::{Result, TeamDocumentRejection};
use store::SqlStore;
use team_docs::{TeamDocumentKind, rejected};

use crate::branch_review::{is_scoped_name, repository_reviews_document};
use crate::team_thread_mirror::names_thread_document;

pub(crate) struct DocumentRequester<'a> {
    pub(crate) path: &'a str,
    pub(crate) common: &'a str,
    pub(crate) trust_scope: &'a str,
}

pub(crate) fn require_repository_document(
    store: &SqlStore,
    repository: &DocumentRequester<'_>,
    document: &str,
) -> Result<()> {
    let holders = store::team_document_holders(store, document)?;
    let owned = match holders.bound {
        Some(bound) => bound == repository.trust_scope,
        None => match TeamDocumentKind::for_document(document)
            .filter(|kind| is_scoped_name(kind.document_prefix(), document))
        {
            Some(TeamDocumentKind::PullRequestThreads) => {
                store::linked_pull_requests(store, repository.common)?
                    .is_some_and(|linked| names_thread_document(&linked, document))
            }
            Some(TeamDocumentKind::Threads | TeamDocumentKind::ReviewState) => {
                repository_reviews_document(store, repository.path, document)?
            }
            Some(TeamDocumentKind::ReadMarks | TeamDocumentKind::Multiplan) | None => {
                let held_here = holders.repositories.iter().any(|held| held == repository.common);
                holders.repositories.iter().all(|held| held == repository.common)
                    && (held_here || !holders.stored)
            }
        },
    };
    if owned { Ok(()) } else { Err(rejected(TeamDocumentRejection::DocumentMismatch)) }
}
