use agents::{LeaseService, SystemLeaseClock};
use shared_errors::Error;
use shared_types::JobId;
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    MutationAdmission, MutationOperation, MutationResult, execute_admitted_guarded_mutation,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const LEASE_CAPACITY: usize = 2;

fn gate(scope: Arc<RepositoryScope>) -> Result<Arc<dyn MutationAdmission>, Error> {
    let leases = Arc::new(
        LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock))
            .map_err(|reason| Error::Validation { reason: reason.to_string() })?,
    );
    Ok(Arc::new(LeaseMutationAdmission::new(scope, leases)))
}

pub async fn execute_mutation(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: MutationOperation,
    job: Option<JobId>,
) -> Result<MutationResult, Error> {
    let admission = Arc::new(scope.admit(&path)?);
    let gate = gate(scope.clone())?;
    execute_admitted_guarded_mutation(
        scope,
        scheduler,
        admission,
        gate,
        workspace_runtime::mutations::AdmittedMutationRequest {
            operation,
            job,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            submodule_source: None,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
        || Ok(()),
    )
    .await
}

pub fn granted_fixture() -> (tempfile::TempDir, PathBuf, Arc<RepositoryScope>, GitScheduler) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join("file.txt"), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let oid = index.write_tree().unwrap();
    let tree = repo.find_tree(oid).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("refs/heads/main"), &signature, &signature, "initial", &tree, &[]).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    (root, path, scope, GitScheduler::new(Default::default()).unwrap())
}
