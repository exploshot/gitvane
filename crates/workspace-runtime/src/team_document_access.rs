use shared_errors::{Result, TeamDocumentRejection};
use store::SqlStore;
use team_docs::{TeamDocumentKind, rejected};

use crate::branch_review::{is_scoped_name, repository_reviews_document};
use crate::team_thread_mirror::names_thread_document;

const UNNAMED_REVIEW: &str =
    "no local branch, stored review root or local pull request names the requested review";
const UNCACHED_PULL_REQUEST: &str =
    "no linked, cached pull request names the requested threads; sync that pull request first";

pub(crate) struct DocumentRequester<'a> {
    pub(crate) path: &'a str,
    pub(crate) common: &'a str,
    pub(crate) trust_scope: &'a str,
}

pub(crate) fn require_held_document(
    store: &SqlStore,
    repository: &DocumentRequester<'_>,
    document: &str,
) -> Result<()> {
    let held = match store::team_document_repository(store, document)? {
        Some(owner) => owner == repository.trust_scope,
        None => derived_here(store, repository, document)?,
    };
    if held { Ok(()) } else { Err(rejected(TeamDocumentRejection::DocumentMismatch)) }
}

fn derived_here(
    store: &SqlStore,
    repository: &DocumentRequester<'_>,
    document: &str,
) -> Result<bool> {
    let kind = TeamDocumentKind::for_document(document)
        .filter(|kind| is_scoped_name(kind.document_prefix(), document));
    let (named, refusal) = match kind {
        Some(TeamDocumentKind::PullRequestThreads) => (
            store::linked_pull_requests(store, repository.common)?
                .is_some_and(|linked| names_thread_document(&linked, document)),
            UNCACHED_PULL_REQUEST,
        ),
        Some(TeamDocumentKind::Threads | TeamDocumentKind::ReviewState) => {
            (repository_reviews_document(store, repository.path, document)?, UNNAMED_REVIEW)
        }
        Some(TeamDocumentKind::ReadMarks | TeamDocumentKind::Multiplan) | None => {
            return Ok(false);
        }
    };
    if !named {
        tracing::warn!(document, "{refusal}");
    }
    Ok(named)
}
