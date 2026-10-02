#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::common;
use ngg::local_clone::{LocalCloneConsent, LocalCloneProgressPublish, LocalCloneRegistry};
use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneFailure,
    CloneJobUpdate, CloneUrl, LocalCloneProgressEvent, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;

const CLONE_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/git-engine/tests/fixtures/clone-shim.sh");
const FIXTURE_URL: &str = "ssh://fixture.example.test/srv/repo.git";
const WAIT_DEADLINE: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const REPOSITORY_HELPER: &str = "local_clone::local_clone_repository_helper";

static SHIM_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

fn shimmed_in_isolated_process(test_name: &str) -> bool {
    if common::delegated_to_isolated_process(test_name) {
        return true;
    }
    ensure_shim_on_path();
    false
}

// see NGG-346: CloneJobRegistry spawns a bare "git" resolved via PATH, so the
// test fixture shim is injected there rather than via an explicit program path.
fn ensure_shim_on_path() {
    let shim_directory = SHIM_DIRECTORY.get_or_init(|| {
        let directory =
            std::env::temp_dir().join(format!("ngg-346-git-shim-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let git_path = directory.join("git");
        fs::copy(CLONE_SHIM, &git_path).unwrap();
        let mut permissions = fs::metadata(&git_path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&git_path, permissions).unwrap();
        directory
    });
    let shim_directory = shim_directory.to_str().unwrap();
    let current = std::env::var("PATH").unwrap_or_default();
    if !current.split(':').any(|segment| segment == shim_directory) {
        unsafe { std::env::set_var("PATH", format!("{shim_directory}:{current}")) };
    }
}

// see NGG-346 (G2): tempdir() roots are not guaranteed canonical on macOS
// (TMPDIR resolves through a /var -> /private/var symlink); every test that
// compares a destination against a granted checkout canonicalizes its root
// once here so both sides of the comparison agree, matching the real
// invariant that RepositoryScope entries are stored already-canonical.
fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let canonical = directory.path().canonicalize().unwrap();
    (directory, canonical)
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

fn start(
    registry: &LocalCloneRegistry,
    destination: &Path,
    publisher: &Arc<RecordingPublisher>,
) -> shared_errors::Result<shared_types::remote_clone::CloneStartOutcome> {
    registry.start(request(destination), publisher.as_publish(), LocalCloneConsent::Granted)
}

// see NGG-346: the inner loop used to assert!()-panic on a timeout instead
// of returning the observed count, so the outer assert_eq!(_, target) below
// was checked only on the branch where it could not fail. Returning the last
// observed count unconditionally makes the outer assertion the real check,
// able to report an expected-vs-actual mismatch instead of a masked panic.
fn wait_for_active_count(registry: &LocalCloneRegistry, target: usize) -> usize {
    let deadline = Instant::now() + WAIT_DEADLINE;
    let mut count = registry.active_job_count().unwrap();
    while count != target && Instant::now() < deadline {
        std::thread::sleep(POLL_INTERVAL);
        count = registry.active_job_count().unwrap();
    }
    count
}

#[derive(Default)]
struct RecordingPublisher {
    finished: Mutex<std::collections::HashMap<RemoteCloneJobId, CloneCompletion>>,
    delivered: Condvar,
}

impl RecordingPublisher {
    fn as_publish(self: &Arc<Self>) -> LocalCloneProgressPublish {
        let this = Arc::clone(self);
        Arc::new(move |event: LocalCloneProgressEvent| {
            if let CloneJobUpdate::Finished(completion) = event.update {
                let mut finished = this.finished.lock().unwrap();
                finished.insert(event.job_id, completion);
                this.delivered.notify_all();
            }
            Ok(())
        })
    }

    fn wait_for_finished(&self, job_id: &RemoteCloneJobId) -> CloneCompletion {
        let (guard, outcome) = self
            .delivered
            .wait_timeout_while(self.finished.lock().unwrap(), WAIT_DEADLINE, |map| {
                !map.contains_key(job_id)
            })
            .unwrap();
        assert!(!outcome.timed_out(), "terminal clone update for {job_id:?} was never delivered");
        guard.get(job_id).cloned().unwrap()
    }
}

// see NGG-346: CloneUrl rejection itself is covered exhaustively by the
// table-driven suite in crates/shared-types/tests/remote_clone.rs; this test
// covers only the local-clone-specific behavior of cancelling a stalled job.
#[test]
fn cancelling_a_stalled_single_job_reports_cancelled() {
    if shimmed_in_isolated_process("local_clone::cancelling_a_stalled_single_job_reports_cancelled")
    {
        return;
    }
    let registry = LocalCloneRegistry::new();
    assert_eq!(registry.active_job_count().unwrap(), 0);

    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("mode"), "stall").unwrap();
    let destination = root.path().join("dest");
    let publisher = Arc::new(RecordingPublisher::default());
    let outcome = start(&registry, &destination, &publisher).unwrap();
    let expected_active = 1;
    assert_eq!(
        wait_for_active_count(&registry, expected_active),
        expected_active,
        "expected {expected_active} active job after start; the counter must leave zero before \
         cancelling it is meaningful"
    );

    registry.cancel(&outcome.job_id).unwrap();
    assert_eq!(publisher.wait_for_finished(&outcome.job_id), CloneCompletion::Cancelled);
}

// see NGG-346 (G1): consent is the first gate inside LocalCloneRegistry::
// start; a Declined decision must refuse before any job is registered or any
// subprocess spawns, and must never leak into the active-job counter.
#[test]
fn declined_consent_refuses_before_any_job_is_registered() {
    if shimmed_in_isolated_process(
        "local_clone::declined_consent_refuses_before_any_job_is_registered",
    ) {
        return;
    }
    let registry = LocalCloneRegistry::new();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("mode"), "success").unwrap();
    let destination = root.path().join("dest");
    let publisher = Arc::new(RecordingPublisher::default());

    let error = registry
        .start(request(&destination), publisher.as_publish(), LocalCloneConsent::Declined)
        .unwrap_err();
    assert!(matches!(error, Error::RemoteClone { reason: RemoteCloneRefusal::ConsentDeclined }));
    let expected_active = 0;
    assert_eq!(
        registry.active_job_count().unwrap(),
        expected_active,
        "a declined consent must never register a job"
    );
    assert!(!destination.exists(), "a declined consent must never reach the clone subprocess");
}

// see NGG-346 (G2): CloneDestination rejection for relative paths and literal
// ".." components is covered exhaustively by the table-driven suite in
// crates/shared-types/tests/remote_clone.rs (case "relative"); verified
// again here only at the construction boundary local_clone.rs relies on, so
// a regression in that upstream guarantee is visible from this crate too.
#[test]
fn a_relative_destination_is_rejected_at_construction_before_reaching_the_registry() {
    let error = CloneDestination::try_from("srv/checkouts/repo".to_owned()).unwrap_err();
    assert!(matches!(error, Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }));
}

// see NGG-346
#[test]
fn an_already_existing_destination_is_rejected_before_any_subprocess_spawns() {
    if shimmed_in_isolated_process(
        "local_clone::an_already_existing_destination_is_rejected_before_any_subprocess_spawns",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("existing");
    fs::create_dir_all(&destination).unwrap();
    fs::write(root.path().join("mode"), "success").unwrap();

    let registry = LocalCloneRegistry::new();
    let publisher = Arc::new(RecordingPublisher::default());
    let outcome = start(&registry, &destination, &publisher).unwrap();

    match publisher.wait_for_finished(&outcome.job_id) {
        CloneCompletion::Failed { failure, .. } => {
            assert_eq!(failure, CloneFailure::DestinationRefused);
        }
        other => panic!("unexpected completion {other:?}"),
    }
    assert!(!root.path().join("argv").exists(), "the shim must never have been executed");
}

// see NGG-346
#[test]
fn cancelling_one_of_two_concurrent_jobs_leaves_the_other_active() {
    if shimmed_in_isolated_process(
        "local_clone::cancelling_one_of_two_concurrent_jobs_leaves_the_other_active",
    ) {
        return;
    }
    let registry = LocalCloneRegistry::new();
    let publisher = Arc::new(RecordingPublisher::default());

    let root_a = tempfile::tempdir().unwrap();
    fs::write(root_a.path().join("mode"), "stall").unwrap();
    let destination_a = root_a.path().join("dest");

    let root_b = tempfile::tempdir().unwrap();
    fs::write(root_b.path().join("mode"), "stall").unwrap();
    let destination_b = root_b.path().join("dest");

    let outcome_a = start(&registry, &destination_a, &publisher).unwrap();
    let outcome_b = start(&registry, &destination_b, &publisher).unwrap();

    let expected_active = 2;
    assert_eq!(
        wait_for_active_count(&registry, expected_active),
        expected_active,
        "expected both jobs active before cancellation is meaningful"
    );

    registry.cancel(&outcome_a.job_id).unwrap();
    assert_eq!(publisher.wait_for_finished(&outcome_a.job_id), CloneCompletion::Cancelled);
    let expected_after_first_cancel = 1;
    assert_eq!(
        wait_for_active_count(&registry, expected_after_first_cancel),
        expected_after_first_cancel,
        "cancelling job a must not remove job b from the registry"
    );

    registry.cancel(&outcome_b.job_id).unwrap();
    assert_eq!(publisher.wait_for_finished(&outcome_b.job_id), CloneCompletion::Cancelled);
    let expected_after_second_cancel = 0;
    assert_eq!(
        wait_for_active_count(&registry, expected_after_second_cancel),
        expected_after_second_cancel
    );
}

// see NGG-346
#[test]
fn cancelling_an_unknown_job_id_is_a_typed_error() {
    let registry = LocalCloneRegistry::new();
    let unknown = RemoteCloneJobId::try_from("local-clone-does-not-exist".to_owned()).unwrap();
    let error = registry.cancel(&unknown).unwrap_err();
    assert!(matches!(error, Error::RemoteClone { reason: RemoteCloneRefusal::UnknownJob }));
}

// see NGG-346 (G2)
#[test]
fn a_destination_inside_a_granted_checkout_is_rejected_before_any_subprocess_spawns() {
    let (_root, root) = canonical_tempdir();
    let checkout = root.join("checkout");
    fs::create_dir_all(checkout.join("nested")).unwrap();
    git2::Repository::init(&checkout).unwrap();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(&checkout).unwrap();
    let identity_text = identity.as_str().to_owned();
    ngg::ipc::dispatch::grant_repository_to_scope(
        identity,
        &checkout,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();

    let destination = checkout.join("nested").join("dest");
    let registry = LocalCloneRegistry::new();
    let publisher = Arc::new(RecordingPublisher::default());
    let error = start(&registry, &destination, &publisher).unwrap_err();
    assert!(matches!(error, Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }));

    ngg::ipc::dispatch::remove_repository_grant(&identity_text).unwrap();
}

// see NGG-346 (G2): the original overlap check compared raw request bytes
// against the granted checkout, so a destination that only lexically avoids
// the checkout but resolves into it through a symlink was never caught.
#[test]
fn a_destination_reached_only_through_a_symlink_into_a_granted_checkout_is_rejected() {
    let (_root, root) = canonical_tempdir();
    let checkout = root.join("checkout");
    fs::create_dir_all(&checkout).unwrap();
    git2::Repository::init(&checkout).unwrap();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(&checkout).unwrap();
    let identity_text = identity.as_str().to_owned();
    ngg::ipc::dispatch::grant_repository_to_scope(
        identity,
        &checkout,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();

    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let link = outside.join("via-symlink");
    std::os::unix::fs::symlink(&checkout, &link).unwrap();
    let destination = link.join("dest");

    let registry = LocalCloneRegistry::new();
    let publisher = Arc::new(RecordingPublisher::default());
    let error = start(&registry, &destination, &publisher).unwrap_err();
    assert!(
        matches!(error, Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }),
        "a symlink into a granted checkout must be caught by canonicalizing the destination \
         before the overlap comparison, not the raw request bytes"
    );

    ngg::ipc::dispatch::remove_repository_grant(&identity_text).unwrap();
}

// see NGG-346 (G2): the overlap check must also refuse when the requested
// destination is an ANCESTOR of an already-granted checkout, not only when
// it is nested inside one; a one-directional starts_with missed this case.
#[test]
fn a_destination_that_is_the_parent_of_a_granted_checkout_is_rejected() {
    let (_root, root) = canonical_tempdir();
    let parent = root.join("workspace");
    let checkout = parent.join("checkout");
    fs::create_dir_all(&checkout).unwrap();
    git2::Repository::init(&checkout).unwrap();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(&checkout).unwrap();
    let identity_text = identity.as_str().to_owned();
    ngg::ipc::dispatch::grant_repository_to_scope(
        identity,
        &checkout,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();

    let registry = LocalCloneRegistry::new();
    let publisher = Arc::new(RecordingPublisher::default());
    let error = start(&registry, &parent, &publisher).unwrap_err();
    assert!(
        matches!(error, Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination }),
        "a destination that is an ancestor of a granted checkout must be refused"
    );

    ngg::ipc::dispatch::remove_repository_grant(&identity_text).unwrap();
}

#[test]
fn a_successful_local_clone_is_granted_and_persisted_before_publication() {
    if shimmed_in_isolated_process(
        "local_clone::a_successful_local_clone_is_granted_and_persisted_before_publication",
    ) {
        return;
    }
    let (_root, root) = canonical_tempdir();
    fs::write(root.join("mode"), "repository").unwrap();
    fs::write(root.join("shim-executable"), std::env::current_exe().unwrap().to_str().unwrap())
        .unwrap();
    fs::write(root.join("shim-helper"), REPOSITORY_HELPER).unwrap();
    let data = root.join("data");
    fs::create_dir(&data).unwrap();
    let sql_store = Arc::new(store::open_app_sql_store(&data).unwrap());
    let destination = root.join("dest");
    let registry = LocalCloneRegistry::new();
    let publisher = Arc::new(RecordingPublisher::default());
    let outcome = registry
        .start_with_store(
            request(&destination),
            publisher.as_publish(),
            LocalCloneConsent::Granted,
            Arc::clone(&sql_store),
        )
        .unwrap();
    assert!(matches!(
        publisher.wait_for_finished(&outcome.job_id),
        CloneCompletion::Succeeded { .. }
    ));
    let admission = ngg::ipc::dispatch::repository_scope().admit(&destination).unwrap();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(&destination).unwrap();
    assert_eq!(admission.local(), destination.as_path());
    let recorded =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    let expected_grants = 1;
    assert_eq!(recorded.grants.len(), expected_grants);
    assert_eq!(recorded.grants[0].identity, identity.as_str());
    assert_eq!(recorded.grants[0].canonical_path, destination.to_str().unwrap());
    ngg::ipc::dispatch::remove_repository_grant(identity.as_str()).unwrap();
}

#[test]
#[ignore = "child process fixture launched only by the clone shim"]
fn local_clone_repository_helper() {
    let destination = std::env::var("GITVANE_CLONE_DESTINATION").unwrap();
    git2::Repository::init(destination).unwrap();
}
