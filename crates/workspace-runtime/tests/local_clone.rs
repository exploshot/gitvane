#![cfg(unix)]

use crate::clone_fixture::{NoStoredCredentials, request, request_from};
use crate::lore_repository::fixture::Fixture;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{CloneCompletion, CloneJobUpdate, CloneStage};
use shared_types::remote_protocol::RemoteCloneJobId;
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const WAIT_DEADLINE: Duration = Duration::from_secs(10);
const LORE_TEST: &str =
    "local_clone::a_lore_clone_leaves_no_partial_copy_and_is_granted_once_whole";
const LORE_CHILD: &str = "GITVANE_LORE_CLONE_TEST";
const LORE_HOST: &str = "127.0.0.1:9";
const LORE_HELPER: &str = r#"#!/bin/sh
read -r request
field() { printf '%s' "$request" | sed -n "s/.*\"$1\":\"\([^\"]*\)\".*/\1/p"; }
waiting=$(field waiting)
mkdir "$waiting/clone"
cp -R SOURCE/. "$waiting/clone"
echo '{"Working":{"done":2048,"total":4096,"steps":1}}'
if [ "$(field repository)" = partial ]; then
  cat > /dev/null
  exit 0
fi
mv "$waiting/clone" "$(field root)"
echo '{"Done":{"Exchanged":{"branch":"main","before":"","revision":"one","number":1}}}'
"#;

#[derive(Default)]
struct RecordingPublisher {
    updates: Mutex<Vec<CloneJobUpdate>>,
    delivered: Condvar,
}

impl RecordingPublisher {
    fn started(&self) {
        let (updates, outcome) = self
            .delivered
            .wait_timeout_while(self.updates.lock().unwrap(), WAIT_DEADLINE, |updates| {
                updates.is_empty()
            })
            .unwrap();
        assert!(!outcome.timed_out());
        assert!(matches!(updates[0], CloneJobUpdate::Progress(_)), "{:?}", updates[0]);
    }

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
    let registry = LocalCloneRegistry::new(
        Arc::new(RepositoryScope::default()),
        Arc::new(NoStoredCredentials),
    );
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
    let registry = LocalCloneRegistry::new(scope, Arc::new(NoStoredCredentials));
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
        let registry = LocalCloneRegistry::new(
            Arc::new(RepositoryScope::default()),
            Arc::new(NoStoredCredentials),
        );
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
    let root = tempfile::tempdir().unwrap();
    let canonical_root = root.path().canonicalize().unwrap();
    let source = canonical_root.join("source");
    git2::Repository::init(&source).unwrap();
    let data = canonical_root.join("data");
    fs::create_dir(&data).unwrap();
    let sql_store = Arc::new(store::open_app_sql_store(&data).unwrap());
    let scope = Arc::new(RepositoryScope::default());
    let registry = LocalCloneRegistry::new(Arc::clone(&scope), Arc::new(NoStoredCredentials));
    let publisher = Arc::new(RecordingPublisher::default());
    let destination = canonical_root.join("dest");
    let publisher_for_registry: Arc<dyn CloneProgressPublisher> = publisher.clone();
    let started = registry
        .start_with_store(
            request_from(source.to_str().unwrap(), &destination),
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
fn a_failed_clone_removes_only_the_folders_it_made() {
    let root = tempfile::tempdir().unwrap();
    let canonical_root = root.path().canonicalize().unwrap();
    let kept = canonical_root.join("kept");
    fs::create_dir(&kept).unwrap();
    let destination = kept.join("made/deeper/dest");
    let registry = LocalCloneRegistry::new(
        Arc::new(RepositoryScope::default()),
        Arc::new(NoStoredCredentials),
    )
    .creating_missing_folders();
    let publisher = Arc::new(RecordingPublisher::default());
    let source = canonical_root.join("no-source");
    let publisher_for_registry: Arc<dyn CloneProgressPublisher> = publisher.clone();
    registry
        .start(
            request_from(source.to_str().unwrap(), &destination),
            publisher_for_registry,
            LocalCloneConsent::Granted,
        )
        .unwrap();
    let (completion, _) = publisher.finished();
    assert!(matches!(completion, CloneCompletion::Failed { .. }));
    assert!(kept.is_dir());
    assert!(!kept.join("made").exists());
}

struct GatedPublisher {
    recorded: RecordingPublisher,
    staged: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl CloneProgressPublisher for GatedPublisher {
    fn publish(&self, job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        if matches!(&update, CloneJobUpdate::Progress(seen) if seen.stage == CloneStage::Starting) {
            self.staged.send(()).unwrap();
            self.release.lock().unwrap().recv_timeout(WAIT_DEADLINE).unwrap();
        }
        self.recorded.publish(job_id, update)
    }
}

#[test]
fn two_failed_clones_into_one_new_folder_leave_nothing_behind() {
    let root = tempfile::tempdir().unwrap();
    let canonical_root = root.path().canonicalize().unwrap();
    let shared = canonical_root.join("made");
    let registry = LocalCloneRegistry::new(
        Arc::new(RepositoryScope::default()),
        Arc::new(NoStoredCredentials),
    )
    .creating_missing_folders();
    let source = canonical_root.join("no-source");
    let clones = ["first", "second"].map(|name| {
        let (staged, is_staged) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let publisher = Arc::new(GatedPublisher {
            recorded: RecordingPublisher::default(),
            staged,
            release: Mutex::new(released),
        });
        let publisher_for_registry: Arc<dyn CloneProgressPublisher> = publisher.clone();
        registry
            .start(
                request_from(source.to_str().unwrap(), &shared.join(name)),
                publisher_for_registry,
                LocalCloneConsent::Granted,
            )
            .unwrap();
        is_staged.recv_timeout(WAIT_DEADLINE).unwrap();
        (publisher, release)
    });
    for (publisher, release) in clones {
        release.send(()).unwrap();
        let (completion, _) = publisher.recorded.finished();
        assert!(matches!(completion, CloneCompletion::Failed { .. }));
    }
    assert!(!shared.exists());
}

#[test]
fn a_lore_clone_leaves_no_partial_copy_and_is_granted_once_whole() {
    let Some(folder) = std::env::var_os(LORE_CHILD).map(std::path::PathBuf::from) else {
        let folder = tempfile::tempdir().unwrap();
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", LORE_TEST, "--nocapture"])
            .env(LORE_CHILD, folder.path().canonicalize().unwrap())
            .env("GITVANE_DATA_DIR", folder.path().canonicalize().unwrap().join("data"))
            .status()
            .unwrap();
        assert!(ran.success());
        assert!(folder.path().join("clones/whole/.lore").is_dir());
        return;
    };
    let mut source = Fixture::new();
    let revision = source.revision(1, [0; 32], &[("a.txt", b"one\n".as_slice())]);
    source.commit(&revision);
    let (programs, clones) = (folder.join("programs"), folder.join("clones"));
    fs::create_dir(&programs).unwrap();
    fs::create_dir(&clones).unwrap();
    let helper = LORE_HELPER.replace("SOURCE", source.root().to_str().unwrap());
    for (name, text) in [("gitvane", ""), (engine_lore_wire::HELPER_PROGRAM, helper.as_str())] {
        fs::write(programs.join(name), text).unwrap();
        fs::set_permissions(programs.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    engine_shared::configure_own_executable(programs.join("gitvane")).unwrap();
    let store = Arc::new(store::open_app_sql_store(&folder.join("data")).unwrap());
    let scope = Arc::new(RepositoryScope::default());
    let registry = LocalCloneRegistry::new(Arc::clone(&scope), Arc::new(NoStoredCredentials))
        .with_lore_server(engine_lore_wire::LoreServer {
            url: format!("lore://{LORE_HOST}"),
            confirmed: vec![LORE_HOST.to_owned()],
            token: None,
        });
    let start = |repository: &str| {
        let publisher = Arc::new(RecordingPublisher::default());
        let url = format!("lore://{LORE_HOST}/{repository}");
        let outcome = registry
            .start_with_store(
                request_from(&url, &clones.join(repository)),
                Arc::clone(&publisher) as Arc<dyn CloneProgressPublisher>,
                LocalCloneConsent::Granted,
                Arc::clone(&store),
                store::DurableGrantee::Gui,
            )
            .unwrap();
        (publisher, outcome)
    };
    let in_clones = || fs::read_dir(&clones).unwrap().count();

    let (publisher, outcome) = start("partial");
    publisher.started();
    assert_eq!(in_clones(), 1);
    registry.cancel(&outcome.job_id).unwrap();
    assert!(matches!(publisher.finished().0, CloneCompletion::Cancelled));
    assert_eq!(in_clones(), 0);

    let (publisher, _) = start("whole");
    let completion = publisher.finished().0;
    assert!(matches!(completion, CloneCompletion::Succeeded { .. }), "{completion:?}");
    assert_eq!(in_clones(), 1);
    assert!(scope.lore_repository(&clones.join("whole")).unwrap().is_some());
    let recorded = store::load_authorized_repositories(&store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(recorded.grants.len(), 1);
}
