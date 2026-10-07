use std::path::Path;

use super::{GitOperationKind, run_repository_operation};
use crate::error::IpcError;
use shared_types::{DependencyAnalysisScope, DependencyInsight};

const OID_HEX_LENGTH: usize = 40;

pub(crate) fn validate_revisions(scope: &DependencyAnalysisScope) -> shared_errors::Result<()> {
    gitvane_core::dependency_local::validate_revisions(scope)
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
    gitvane_core::dependency_local::read_at(repo_path, scope)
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
