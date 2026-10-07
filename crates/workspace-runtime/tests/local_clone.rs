#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneJobUpdate,
    CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const CLONE_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/clone-shim.sh");
const FIXTURE_URL: &str = "ssh://fixture.example.test/srv/repo.git";
const WAIT_DEADLINE: Duration = Duration::from_secs(10);
const SHIM_WORKER: &str = "GV_LOCAL_CLONE_SHIM_WORKER";
const REPOSITORY_HELPER: &str = "local_clone::clone_repository_helper";

static SHIM_DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();

fn run_with_isolated_shim(test: &str) -> bool {
    if std::env::var(SHIM_WORKER).as_deref() == Ok("1") {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--nocapture", "--test-threads=1"])
        .env(SHIM_WORKER, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    true
}

fn ensure_shim_on_path() {
    let directory = SHIM_DIRECTORY.get_or_init(|| {
        let directory = tempfile::tempdir().unwrap();
        symlink(CLONE_SHIM, directory.path().join("git")).unwrap();
        directory
    });
    let directory = directory.path().to_str().unwrap();
    let current = std::env::var("PATH").unwrap_or_default();
    if !current.split(':').any(|segment| segment == directory) {
        unsafe { std::env::set_var("PATH", format!("{directory}:{current}")) };
    }
}

fn request(destination: &Path) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(FIXTURE_URL.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}

#[derive(Default)]
struct RecordingPublisher {
    updates: Mutex<Vec<CloneJobUpdate>>,
    delivered: Condvar,
}

impl RecordingPublisher {
    fn finished(&self) -> (CloneCompletion, usize) {
        let (updates, outcome) = self
            .delivered
            .wait_timeout_while(self.updates.lock().unwrap(), WAIT_DEADLINE, |updates| {
                !updates.iter().any(|update| matches!(update, CloneJobUpdate::Finished(_)))
            })
            .unwrap();
        assert!(!outcome.timed_out());
        let progress_count =
            updates.iter().filter(|update| matches!(update, CloneJobUpdate::Progress(_))).count();
        let completion = updates
            .iter()
            .find_map(|update| match update {
                CloneJobUpdate::Finished(value) => Some(value.clone()),
                CloneJobUpdate::Progress(_) => None,
            })
            .unwrap();
        (completion, progress_count)
    }
}

impl CloneProgressPublisher for RecordingPublisher {
    fn publish(&self, _job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        let mut updates = self.updates.lock().unwrap();
        updates.push(update);
        self.delivered.notify_all();
        Ok(())
    }
}

#[test]
fn runtime_refuses_declined_consent_before_starting_clone() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("dest");
    let registry = LocalCloneRegistry::new(Arc::new(RepositoryScope::default()));
    let result = registry.start(
        request(&destination),
        Arc::new(RecordingPublisher::default()),
        LocalCloneConsent::Declined,
    );
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::ConsentDeclined })
    ));
    assert_eq!(registry.active_job_count().unwrap(), 0);
    assert!(!destination.exists());
}

#[test]
fn runtime_refuses_clone_into_scoped_repository() {
    let root = tempfile::tempdir().unwrap();
    let canonical_root = root.path().canonicalize().unwrap();
    let checkout = canonical_root.join("checkout");
    fs::create_dir(&checkout).unwrap();
    git2::Repository::init(&checkout).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&checkout).unwrap();
    scope.grant_repository_identity(identity, &checkout, GrantSource::UserDialog).unwrap();
    let registry = LocalCloneRegistry::new(scope);
    let destination = checkout.join("clone");
    let result = registry.start(
        request(&destination),
        Arc::new(RecordingPublisher::default()),
        LocalCloneConsent::Granted,
    );
    assert!(matches!(
        result,
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
    ));
    assert_eq!(registry.active_job_count().unwrap(), 0);
    assert!(!destination.exists());
}

#[test]
fn runtime_refuses_clone_into_durable_gui_or_cli_grant_without_scope() {
    let root = tempfile::tempdir().unwrap();
    let canonical_root = root.path().canonicalize().unwrap();
    let data = canonical_root.join("data");
    fs::create_dir(&data).unwrap();
    let sql_store = Arc::new(store::open_app_sql_store(&data).unwrap());
    let grantees = [store::DurableGrantee::Gui, store::DurableGrantee::Cli];
    assert_eq!(grantees.len(), 2);
    for grantee in grantees {
        let checkout = canonical_root.join(format!("checkout-{grantee:?}"));
        fs::create_dir(&checkout).unwrap();
        git2::Repository::init(&checkout).unwrap();
        let identity = repository_identity_from_directory(&checkout).unwrap();
        store::record_authorized_repository(
            &sql_store,
            grantee,
            identity.as_str(),
            checkout.to_str().unwrap(),
        )
        .unwrap();
        let registry = LocalCloneRegistry::new(Arc::new(RepositoryScope::default()));
        let destination = checkout.join("clone");
        let result = registry.start_with_store(
            request(&destination),
            Arc::new(RecordingPublisher::default()),
            LocalCloneConsent::Granted,
            Arc::clone(&sql_store),
            grantee,
        );
        assert!(matches!(
            result,
            Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })
        ));
        assert_eq!(registry.active_job_count().unwrap(), 0);
        assert!(!destination.exists());
    }
}

#[test]
fn runtime_clone_publishes_progress_and_records_cli_grant() {
    if run_with_isolated_shim("local_clone::runtime_clone_publishes_progress_and_records_cli_grant")
    {
        return;
    }
    ensure_shim_on_path();
    let root = tempfile::tempdir().unwrap();
    let canonical_root = root.path().canonicalize().unwrap();
    fs::write(canonical_root.join("mode"), "repository").unwrap();
    fs::write(
        canonical_root.join("shim-executable"),
        std::env::current_exe().unwrap().to_str().unwrap(),
    )
    .unwrap();
    fs::write(canonical_root.join("shim-helper"), REPOSITORY_HELPER).unwrap();
    let data = canonical_root.join("data");
    fs::create_dir(&data).unwrap();
    let sql_store = Arc::new(store::open_app_sql_store(&data).unwrap());
    let scope = Arc::new(RepositoryScope::default());
    let registry = LocalCloneRegistry::new(Arc::clone(&scope));
    let publisher = Arc::new(RecordingPublisher::default());
    let destination = canonical_root.join("dest");
    let publisher_for_registry: Arc<dyn CloneProgressPublisher> = publisher.clone();
    let started = registry
        .start_with_store(
            request(&destination),
            publisher_for_registry,
            LocalCloneConsent::Granted,
            Arc::clone(&sql_store),
            store::DurableGrantee::Cli,
        )
        .unwrap();
    let (completion, progress_count) = publisher.finished();
    assert!(progress_count > 0);
    assert!(matches!(completion, CloneCompletion::Succeeded { .. }));
    assert_eq!(started.destination.as_str(), destination.to_str().unwrap());
    let admission = scope.admit(&destination).unwrap();
    assert_eq!(admission.local(), destination.as_path());
    let identity = repository_identity_from_directory(&destination).unwrap();
    let cli = store::load_authorized_repositories(&sql_store, store::DurableGrantee::Cli).unwrap();
    assert_eq!(cli.grants.len(), 1);
    assert_eq!(cli.grants[0].identity, identity.as_str());
    let gui = store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(gui.grants.len(), 0);
}

#[test]
fn runtime_cancel_unknown_job_is_typed() {
    let registry = LocalCloneRegistry::new(Arc::new(RepositoryScope::default()));
    let unknown = RemoteCloneJobId::try_from("local-clone-does-not-exist".to_owned()).unwrap();
    assert!(matches!(
        registry.cancel(&unknown),
        Err(Error::RemoteClone { reason: RemoteCloneRefusal::UnknownJob })
    ));
}

#[test]
#[ignore = "child process fixture launched only by the clone shim"]
fn clone_repository_helper() {
    let destination = std::env::var("GITVANE_CLONE_DESTINATION").unwrap();
    git2::Repository::init(destination).unwrap();
}
