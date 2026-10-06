use agents::{LeaseService, SystemLeaseClock, WorktreeAuthority};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::agent_leases::{break_agent_lease, list_repository_leases};

struct FixtureAuthority(PathBuf, PathBuf);
impl WorktreeAuthority for FixtureAuthority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }
    fn common_repository_path(&self) -> &Path {
        &self.1
    }
    fn validate(&self) -> Result<(), agents::LeaseError> {
        if self.0.is_dir() { Ok(()) } else { Err(agents::LeaseError::AuthorityRefused) }
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}

fn repository(root: &Path) -> (PathBuf, PathBuf) {
    match git2::Repository::init(root) {
        Ok(_) => (),
        Err(error) => panic!("failed to init fixture repository: {error}"),
    }
    let canonical = match root.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) => panic!("failed to canonicalize {}: {error}", root.display()),
    };
    let path = match canonical.to_str() {
        Some(path) => path,
        None => panic!("fixture repository path is not UTF-8"),
    };
    let common = match git_engine::repository_identity(path) {
        Ok(common) => common,
        Err(error) => panic!("failed to derive common repository path: {error}"),
    };
    (canonical, common)
}

#[tokio::test]
async fn break_lease_refuses_a_valid_id_scoped_to_a_different_repository() {
    let root_a = match tempfile::tempdir() {
        Ok(root) => root,
        Err(error) => panic!("failed to create tempdir: {error}"),
    };
    let root_b = match tempfile::tempdir() {
        Ok(root) => root,
        Err(error) => panic!("failed to create tempdir: {error}"),
    };
    let (canonical_a, common_a) = repository(root_a.path());
    let (canonical_b, common_b) = repository(root_b.path());
    let repo_b_str = match canonical_b.to_str() {
        Some(text) => text.to_owned(),
        None => panic!("fixture repository b path is not UTF-8"),
    };

    let leases = match LeaseService::new(2, Arc::new(SystemLeaseClock::default())) {
        Ok(leases) => leases,
        Err(error) => panic!("failed to construct lease service: {error}"),
    };
    let session = match leases.open_session("AgentQ") {
        Ok(session) => session,
        Err(error) => panic!("failed to open lease session: {error}"),
    };
    let handle = match leases.register_worktree(Arc::new(FixtureAuthority(canonical_a, common_a))) {
        Ok(handle) => handle,
        Err(error) => panic!("failed to register worktree: {error}"),
    };
    let worker = match leases.acquire(&session, &handle, "run-a", Duration::from_secs(600)) {
        Ok(worker) => worker,
        Err(error) => panic!("failed to acquire lease: {error}"),
    };
    let lease_id = worker.id().to_hex();

    let result = break_agent_lease(&common_b, &lease_id, &leases);
    match result {
        Err(shared_errors::Error::AgentLeaseNotFound { lease_id: refused }) => {
            assert_eq!(refused, lease_id);
        }
        other => panic!(
            "a lease scoped to repository A must be refused when targeted through \
             repository B's common path; got {other:?}"
        ),
    }
    match worker.checkpoint() {
        Ok(()) => (),
        Err(error) => {
            panic!("repository B's refusal must not disturb repository A's lease: {error:?}")
        }
    }

    let repository_a_population = leases.snapshot().unwrap().len();
    assert!(repository_a_population >= 1);
    let listed_for_b = match list_repository_leases(&repo_b_str, &leases) {
        Ok(listed) => listed,
        Err(error) => panic!("expected a listing for repository B, got {error:?}"),
    };
    assert!(
        listed_for_b.is_empty(),
        "repository B must not observe repository A's lease: {listed_for_b:?}"
    );

    drop(worker);
    drop(session);
}
