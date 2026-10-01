use std::collections::{BTreeMap, BTreeSet};

use std::path::Path;

use super::{run_repository_operation, GitOperationKind};
use crate::error::IpcError;
use dependency_insights::revision::{self, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS};
use shared_types::{DependencyAnalysisScope, DependencyInsight};

const INVALID_REPOSITORY: &str = "repository identity is not UTF-8";
const INCOMPLETE_TREE: &str = "manifest tree listing exceeded its bound";
const DOCUMENT_LIMIT: &str = "revision documents exceeded their byte or count budget";
const MISSING_DOCUMENT: &str = "listed revision document is unavailable";
const OID_HEX_LENGTH: usize = 40;
const MIN_OID_PREFIX_LENGTH: usize = 4;

pub(crate) fn validate_revisions(scope: &DependencyAnalysisScope) -> shared_errors::Result<()> {
    let validate = |revision: &str| {
        if !(MIN_OID_PREFIX_LENGTH..=OID_HEX_LENGTH).contains(&revision.len())
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(shared_errors::Error::RevisionInvalid { revision: revision.to_owned() });
        }
        Ok(())
    };
    validate(&scope.head_revision)?;
    if let Some(revision) = &scope.base_revision {
        validate(revision)?;
    }
    Ok(())
}

pub(crate) fn validate_review_revisions(
    scope: &DependencyAnalysisScope,
) -> shared_errors::Result<()> {
    validate_revisions(scope)?;
    for revision in std::iter::once(&scope.head_revision).chain(scope.base_revision.iter()) {
        if revision.len() != OID_HEX_LENGTH {
            return Err(shared_errors::Error::RevisionInvalid { revision: revision.to_owned() });
        }
    }
    Ok(())
}

pub(crate) fn read_at(
    repo_path: &Path,
    scope: &DependencyAnalysisScope,
) -> shared_errors::Result<(Vec<DependencyInsight>, Vec<DependencyInsight>)> {
    validate_revisions(scope)?;
    let path = repo_path.to_str().ok_or_else(|| revision::invalid(INVALID_REPOSITORY))?;
    let source = git_engine::RevisionBlobSource::open(path)?;
    let parse = |revision: &str| -> shared_errors::Result<Vec<DependencyInsight>> {
        let resolved = git_engine::resolve_commit_oid_prefix(path, revision)?;
        let reader = source.revision(&resolved)?;
        let names: BTreeSet<_> = revision::MANIFEST_NAMES
            .iter()
            .chain(&revision::RELATED_NAMES)
            .map(|name| (*name).to_owned())
            .collect();
        let listing = reader.list_blob_paths_by_name(&names)?;
        if listing.truncation != git_engine::RevisionTreeListingTruncation::Complete {
            return Err(revision::invalid(INCOMPLETE_TREE));
        }
        if listing.paths.len() > MAX_REVISION_DOCUMENTS {
            return Err(revision::invalid(DOCUMENT_LIMIT));
        }
        let mut documents = BTreeMap::new();
        let mut total = 0usize;
        for path in listing.paths {
            let bytes = reader
                .read_blob_bytes(&path)?
                .ok_or_else(|| revision::invalid(MISSING_DOCUMENT))?;
            total =
                total.checked_add(bytes.len()).ok_or_else(|| revision::invalid(DOCUMENT_LIMIT))?;
            if total > MAX_REVISION_BYTES {
                return Err(revision::invalid(DOCUMENT_LIMIT));
            }
            documents.insert(path, bytes);
        }
        revision::analyze(&documents, &scope.ecosystems)
    };
    let head = parse(&scope.head_revision)?;
    let base = match &scope.base_revision {
        Some(revision) => parse(revision)?,
        None => Vec::new(),
    };
    Ok((base, head))
}

pub async fn read_local(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyInsight>), IpcError> {
    let path = repo_path.clone();
    run_repository_operation(repo_path, GitOperationKind::Read, move || {
        read_at(Path::new(&path), &scope)
    })
    .await
}
