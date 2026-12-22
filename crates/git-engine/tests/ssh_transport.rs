#![cfg(unix)]

use std::ffi::OsString;
use std::fs::File;
#[cfg(target_os = "macos")]
use std::io::Read;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;

use common::script_fixture;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};

use git_engine::{
    CloneProcess, CredentialRequest, CredentialSource, GitCredential, SshTransport, fetch_remote,
};
use shared_errors::{Error, TransportCause};
use shared_types::{FetchRequest, PullPolicy, PullRequest, PullStatus};

use crate::common;

use common::bare_remote::{
    BareRemoteFixture, FETCH_REFSPEC, LOCAL_CONTENT, LOCAL_MESSAGE, MAIN_REF, TRACKED_FILE,
    TRACKING_REF,
};
use common::{commit_all, install_pre_push_hook, write_file};
use git_engine::{
    DeleteRemoteBranchRequest, PushRefspecRequest, PushRequest, TransportCheckpointPhase,
    delete_remote_branch_with_checkpoint, fetch_remote_with_checkpoint,
    push_branch_with_checkpoint, push_refspec_with_checkpoint,
};
use shared_types::PushWarning;
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneUrl,
};

const REMOTE_URL: &str = "git@example.test:repository.git";
const MISSING_TRACKING_TARGET: &str = "refs/heads/missing";
const DENY_DELETE_CURRENT: &str = "receive.denyDeleteCurrent";
const ALLOW_CURRENT_BRANCH_DELETION: &str = "ignore";
const ENV_KEYS: [&str; 31] = [
    "PATH",
    "HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "SSH_ASKPASS",
    "GIT_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
    "DISPLAY",
    "SSH_AUTH_SOCK",
    "GIT_SSH_VARIANT",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GITVANE_GIT_SERVER_TIMEOUT_MS",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_KEY_0",
    "GIT_CONFIG_VALUE_0",
    "GIT_PREFIX",
    "GIT_CONFIG",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
];
static ENV_LOCK: Mutex<()> = Mutex::new(());
const ISOLATED_SSH_TEST: &str = "GITVANE_SSH_TRANSPORT_ISOLATED";

fn isolated_ssh_test(name: &str) -> bool {
    if std::env::var_os(ISOLATED_SSH_TEST).is_some() {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(ISOLATED_SSH_TEST, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
    true
}

struct Environment {
    _lock: MutexGuard<'static, ()>,
    previous: Vec<(&'static str, Option<OsString>)>,
}

impl Environment {
    fn new(root: &Path) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = ENV_KEYS.iter().map(|key| (*key, std::env::var_os(key))).collect();
        let home = root.join("home");
        std::fs::create_dir(&home).unwrap();
        let global = root.join("global.gitconfig");
        std::fs::write(&global, "").unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let mut paths = vec![root.to_path_buf()];
        paths.extend(std::env::split_paths(&path));
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        unsafe { std::env::set_var("HOME", home) };
        unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", global) };
        unsafe { std::env::set_var("GIT_CONFIG_NOSYSTEM", "1") };
        unsafe { std::env::remove_var("GIT_SSH_COMMAND") };
        unsafe { std::env::remove_var("GIT_SSH") };
        unsafe { std::env::remove_var("SSH_ASKPASS") };
        unsafe { std::env::remove_var("GIT_ASKPASS") };
        unsafe { std::env::remove_var("SSH_ASKPASS_REQUIRE") };
        unsafe { std::env::remove_var("DISPLAY") };
        unsafe { std::env::remove_var("SSH_AUTH_SOCK") };
        for key in &ENV_KEYS[11..] {
            unsafe { std::env::remove_var(key) };
        }
        Self { _lock: lock, previous }
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        for (key, value) in &self.previous {
            match value {
                Some(value) => unsafe { std::env::set_var(key, value) },
                None => unsafe { std::env::remove_var(key) },
            }
        }
    }
}

struct NoCredential;

impl CredentialSource for NoCredential {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential, Error> {
        panic!("SSH transport called the libgit2 credential callback")
    }

    fn interactive_credentials(&self) -> bool {
        false
    }

    fn ssh_transport(&self, _: &CredentialRequest) -> Result<SshTransport, Error> {
        Ok(SshTransport::UserConfig)
    }
}

struct SignallingCredential {
    authorized: Mutex<mpsc::Sender<String>>,
}

impl CredentialSource for SignallingCredential {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential, Error> {
        panic!("SSH transport called the libgit2 credential callback")
    }

    fn ssh_transport(&self, request: &CredentialRequest) -> Result<SshTransport, Error> {
        self.authorized.lock().unwrap().send(request.url().to_owned()).unwrap();
        Ok(SshTransport::UserConfig)
    }
}

struct RefusingCredential;

impl CredentialSource for RefusingCredential {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential, Error> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}

struct AgentCredential;

impl CredentialSource for AgentCredential {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential, Error> {
        Ok(GitCredential::SshAgent { username: request.username_from_url().unwrap().to_owned() })
    }
}

struct InteractiveCredential;

impl CredentialSource for InteractiveCredential {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential, Error> {
        panic!("interactive SSH transport called the libgit2 credential callback")
    }

    fn interactive_credentials(&self) -> bool {
        true
    }

    fn ssh_transport(&self, _: &CredentialRequest) -> Result<SshTransport, Error> {
        Ok(SshTransport::UserConfig)
    }
}

fn repository(root: &Path) -> git2::Repository {
    let repo = git2::Repository::init(root.join("repository")).unwrap();
    repo.remote("origin", REMOTE_URL).unwrap();
    repo
}

fn fetch(repo: &git2::Repository) -> Result<shared_types::FetchOutcome, Error> {
    let path = repo.workdir().unwrap().to_str().unwrap();
    fetch_remote(
        path,
        &FetchRequest {
            remote_name: "origin".to_owned(),
            refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".to_owned()],
            prune: false,
            download_tags: false,
        },
        &NoCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

fn script(path: &Path, body: &str) -> PathBuf {
    let executable = script_fixture::write_executable(path, body);
    assert!(std::fs::symlink_metadata(&executable).unwrap().file_type().is_symlink());
    assert!(script_fixture::body_path(&executable).is_file());
    executable
}

fn local_transport(fixture: &BareRemoteFixture) -> PathBuf {
    let command = script(
        &fixture.root().join("ssh-local"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n *git-upload-pack*) exec git-upload-pack '{}' ;;\n *git-receive-pack*) exec git-receive-pack '{}' ;;\nesac\nexit 1\n",
            fixture.remote.path().display(),
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", &command) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    command
}

fn allow_current_branch_deletion(fixture: &BareRemoteFixture) {
    fixture
        .remote
        .config()
        .unwrap()
        .set_str(DENY_DELETE_CURRENT, ALLOW_CURRENT_BRANCH_DELETION)
        .unwrap();
}

fn fixture_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn request() -> FetchRequest {
    FetchRequest {
        remote_name: "origin".to_owned(),
        refspecs: vec![FETCH_REFSPEC.to_owned()],
        prune: false,
        download_tags: false,
    }
}

fn advance_local(fixture: &BareRemoteFixture) -> git2::Oid {
    let parent = fixture.local.head().unwrap().target().unwrap();
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, LOCAL_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, LOCAL_MESSAGE, Some(parent))
}

#[test]
fn ssh_fetch_downloads_then_checks_publication_and_reports_update() {
    if isolated_ssh_test(
        "ssh_transport::ssh_fetch_downloads_then_checks_publication_and_reports_update",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-fetch-success");
    local_transport(&fixture);
    let old = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let new = fixture.advance_remote();
    let phases = Mutex::new(Vec::new());
    let refused = fetch_remote_with_checkpoint(
        fixture_path(&fixture),
        &request(),
        &NoCredential,
        &|phase| {
            phases.lock().unwrap().push(phase);
            assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
            if phase == TransportCheckpointPhase::FetchBeforeTipUpdate {
                Err(Error::Validation { reason: "checkpoint refused".to_owned() })
            } else {
                Ok(())
            }
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
    let observed = phases.lock().unwrap();
    assert!(!observed.is_empty());
    assert_eq!(observed.last().copied(), Some(TransportCheckpointPhase::FetchBeforeTipUpdate));
    drop(observed);
    let outcome = fetch_remote_with_checkpoint(
        fixture_path(&fixture),
        &request(),
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), new);
    assert_eq!(outcome.updates.len(), 1);
    assert_eq!(outcome.updates[0].old_oid, old.to_string());
    assert_eq!(outcome.updates[0].new_oid, new.to_string());
    let references: Vec<_> = fixture
        .local
        .references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_owned())
        .collect();
    assert!(references.len() >= 2);
    assert!(references.iter().all(|name| !name.starts_with("refs/gitvane/staging/")));
}

#[test]
fn ssh_child_does_not_inherit_repository_config_environment() {
    if isolated_ssh_test("ssh_transport::ssh_child_does_not_inherit_repository_config_environment")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-config-env-scrub");
    local_transport(&fixture);
    let leaked = temp.path().join("leaked");
    let wrapper = script(
        &temp.path().join("inspect-ssh-env"),
        &format!(
            "#!/bin/sh\nif [ -n \"${{GIT_CONFIG_PARAMETERS+x}}${{GIT_CONFIG_COUNT+x}}${{GIT_PREFIX+x}}${{GIT_CONFIG+x}}${{GIT_IMPLICIT_WORK_TREE+x}}${{GIT_GRAFT_FILE+x}}${{GIT_NO_REPLACE_OBJECTS+x}}${{GIT_REPLACE_REF_BASE+x}}${{GIT_SHALLOW_FILE+x}}\" ]; then printf leaked > '{}'; exit 1; fi\ncase \"$*\" in *git-upload-pack*) exec git-upload-pack '{}' ;; esac\nexit 1\n",
            leaked.display(),
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", wrapper) };
    unsafe { std::env::set_var("GIT_CONFIG_PARAMETERS", "'user.name=leak'") };
    unsafe { std::env::set_var("GIT_CONFIG_COUNT", "1") };
    unsafe { std::env::set_var("GIT_CONFIG_KEY_0", "user.email") };
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", "leak@example.test") };
    unsafe { std::env::set_var("GIT_PREFIX", "wrong-prefix") };
    let empty_config = temp.path().join("empty.gitconfig");
    std::fs::write(&empty_config, "").unwrap();
    unsafe { std::env::set_var("GIT_CONFIG", &empty_config) };
    unsafe { std::env::set_var("GIT_IMPLICIT_WORK_TREE", "1") };
    unsafe { std::env::set_var("GIT_GRAFT_FILE", temp.path().join("absent-grafts")) };
    unsafe { std::env::set_var("GIT_NO_REPLACE_OBJECTS", "1") };
    unsafe { std::env::set_var("GIT_REPLACE_REF_BASE", "refs/replace/") };
    let shallow = temp.path().join("invalid-shallow");
    std::fs::write(&shallow, "not-an-object-id\n").unwrap();
    unsafe { std::env::set_var("GIT_SHALLOW_FILE", &shallow) };
    fixture.advance_remote();
    assert!(
        fetch_remote(
            fixture_path(&fixture),
            &request(),
            &NoCredential,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_ok()
    );
    assert!(!leaked.exists());
}

#[test]
fn ssh_child_does_not_inherit_repository_namespace() {
    if isolated_ssh_test("ssh_transport::ssh_child_does_not_inherit_repository_namespace") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-namespace-env-scrub");
    local_transport(&fixture);
    let leaked = temp.path().join("leaked-namespace");
    let wrapper = script(
        &temp.path().join("inspect-ssh-namespace"),
        &format!(
            "#!/bin/sh\nif [ -n \"${{GIT_NAMESPACE+x}}\" ]; then printf leaked > '{}'; exit 1; fi\ncase \"$*\" in *git-upload-pack*) exec git-upload-pack '{}' ;; esac\nexit 1\n",
            leaked.display(),
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", wrapper) };
    fixture.advance_remote();
    unsafe { std::env::set_var("GIT_NAMESPACE", "wrong-namespace") };
    assert!(
        fetch_remote(
            fixture_path(&fixture),
            &request(),
            &NoCredential,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_ok()
    );
    assert!(!leaked.exists());
}

#[test]
fn ssh_push_and_delete_succeed_with_repository_environment_removed() {
    if isolated_ssh_test(
        "ssh_transport::ssh_push_and_delete_succeed_with_repository_environment_removed",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-delete-success");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
    let new = advance_local(&fixture);
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    fixture
        .local
        .tag(
            "unrequested",
            &fixture.local.find_object(new, None).unwrap(),
            &signature,
            "fixture",
            false,
        )
        .unwrap();
    fixture.local.config().unwrap().set_bool("push.followTags", true).unwrap();
    unsafe { std::env::set_var("GIT_DIR", temp.path().join("other.git")) };
    unsafe { std::env::set_var("GIT_WORK_TREE", temp.path().join("wrong-tree")) };
    unsafe { std::env::set_var("GIT_INDEX_FILE", temp.path().join("wrong-index")) };
    unsafe { std::env::set_var("GIT_OBJECT_DIRECTORY", temp.path().join("wrong-objects")) };
    unsafe {
        std::env::set_var("GIT_ALTERNATE_OBJECT_DIRECTORIES", temp.path().join("wrong-alternates"))
    };
    unsafe { std::env::set_var("GIT_COMMON_DIR", temp.path().join("wrong-common")) };
    unsafe { std::env::set_var("GIT_NAMESPACE", "wrong-namespace") };
    let push_phases = Mutex::new(Vec::new());
    let push = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|phase| {
            push_phases.lock().unwrap().push(phase);
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(push.local_oid, new.to_string());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), new);
    assert!(fixture.remote.find_reference("refs/tags/unrequested").is_err());
    let observed_push = push_phases.lock().unwrap();
    assert!(!observed_push.is_empty());
    assert!(observed_push.contains(&TransportCheckpointPhase::PushBeforeUpload));
    drop(observed_push);
    let delete_request = DeleteRemoteBranchRequest {
        remote_name: "origin".to_owned(),
        branch_name: "main".to_owned(),
        expected_remote_oid: Some(new.to_string()),
    };
    let refused = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &delete_request,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::PushRejected { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
    allow_current_branch_deletion(&fixture);
    let delete_phases = Mutex::new(Vec::new());
    let deletion = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &delete_request,
        &NoCredential,
        &|phase| {
            delete_phases.lock().unwrap().push(phase);
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(deletion.deleted_remote_oid, new.to_string());
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
    assert!(fixture.local.find_reference(TRACKING_REF).is_err());
    let observed_delete = delete_phases.lock().unwrap();
    assert!(!observed_delete.is_empty());
    assert!(observed_delete.contains(&TransportCheckpointPhase::PushBeforeUpload));
}

#[test]
fn ssh_delete_reports_stale_tracking_ref_after_remote_accepts_deletion() {
    if isolated_ssh_test(
        "ssh_transport::ssh_delete_reports_stale_tracking_ref_after_remote_accepts_deletion",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-delete-stale-tracking-ref");
    local_transport(&fixture);
    allow_current_branch_deletion(&fixture);
    let remote_oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let tracking_before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let lock = fixture.local.path().join("refs/remotes/origin/main.lock");
    std::fs::write(&lock, "tracking deletion blocked").unwrap();

    let outcome = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: Some(remote_oid.to_string()),
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), tracking_before);
    assert_eq!(outcome.deleted_remote_oid, remote_oid.to_string());
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    std::fs::remove_file(lock).unwrap();
}

#[test]
fn ssh_delete_reports_symbolic_tracking_ref_without_target() {
    if isolated_ssh_test("ssh_transport::ssh_delete_reports_symbolic_tracking_ref_without_target") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-delete-symbolic-tracking-ref");
    local_transport(&fixture);
    allow_current_branch_deletion(&fixture);
    let remote_oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture
        .local
        .reference_symbolic(TRACKING_REF, MISSING_TRACKING_TARGET, true, "symbolic tracking")
        .unwrap();
    assert!(fixture.local.find_reference(TRACKING_REF).unwrap().target().is_none());
    let lock = fixture.local.path().join("refs/remotes/origin/main.lock");
    std::fs::write(&lock, "tracking deletion blocked").unwrap();

    let outcome = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: Some(remote_oid.to_string()),
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
    assert!(fixture.local.find_reference(TRACKING_REF).is_ok());
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    std::fs::remove_file(lock).unwrap();
}

#[test]
fn ssh_push_reports_stale_tracking_ref_after_remote_accepts_update() {
    if isolated_ssh_test(
        "ssh_transport::ssh_push_reports_stale_tracking_ref_after_remote_accepts_update",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-stale-tracking-ref");
    local_transport(&fixture);
    let old = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let new = advance_local(&fixture);
    let lock = fixture.local.path().join("refs/remotes/origin/main.lock");
    std::fs::write(&lock, "tracking update blocked").unwrap();

    let outcome = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    std::fs::remove_file(lock).unwrap();
}

#[test]
fn ssh_push_ignores_tracking_ref_without_fetch_mapping() {
    if isolated_ssh_test("ssh_transport::ssh_push_ignores_tracking_ref_without_fetch_mapping") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-unmapped-tracking-ref");
    local_transport(&fixture);
    fixture
        .local
        .config()
        .unwrap()
        .set_str("remote.origin.fetch", "+refs/heads/other:refs/remotes/origin/other")
        .unwrap();
    let old = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let new = advance_local(&fixture);

    let outcome = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
    assert!(!outcome.warnings.contains(&PushWarning::TrackingRefStale));
}

#[test]
fn ssh_delete_refuses_concurrent_remote_deletion_after_failed_push() {
    if isolated_ssh_test(
        "ssh_transport::ssh_delete_refuses_concurrent_remote_deletion_after_failed_push",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-delete-concurrent-deletion");
    local_transport(&fixture);
    allow_current_branch_deletion(&fixture);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let hook = format!(
        "#!/bin/sh\nset -e\nenv -u GIT_DIR -u GIT_WORK_TREE git --git-dir='{}' update-ref -d {MAIN_REF} {before}\n",
        fixture.remote.path().display(),
    );
    install_pre_push_hook(&fixture.local, &hook);

    let error = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: Some(before.to_string()),
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::RemoteBranchDeleteRefused {
        expected_remote_oid, advertised_remote_oid: None, ..
    } if expected_remote_oid == before.to_string()));
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
}

#[test]
fn ssh_delete_refuses_stale_expected_remote_oid() {
    if isolated_ssh_test("ssh_transport::ssh_delete_refuses_stale_expected_remote_oid") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-delete-stale-lease");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let advanced = fixture.advance_remote();
    let request = DeleteRemoteBranchRequest {
        remote_name: "origin".to_owned(),
        branch_name: "main".to_owned(),
        expected_remote_oid: Some(old.to_string()),
    };

    let error = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::RemoteBranchDeleteRefused { .. }));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), advanced);
}

#[test]
fn ssh_delete_without_lease_refuses_move_after_pre_push_hook() {
    if isolated_ssh_test("ssh_transport::ssh_delete_without_lease_refuses_move_after_pre_push_hook")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-delete-unleased-hook-race");
    local_transport(&fixture);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let moved = fixture.advance_remote();
    fixture.remote.reference(MAIN_REF, before, true, "fixture").unwrap();
    let hook_input = temp.path().join("hook-input");
    let hook = format!(
        "#!/bin/sh\nset -e\ncat > '{}'\nenv -u GIT_DIR -u GIT_WORK_TREE git --git-dir='{}' update-ref {MAIN_REF} {moved} {before}\n",
        hook_input.display(),
        fixture.remote.path().display(),
    );
    install_pre_push_hook(&fixture.local, &hook);

    let error = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: None,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::RemoteBranchDeleteRefused {
        expected_remote_oid, advertised_remote_oid: Some(advertised_remote_oid), ..
    } if expected_remote_oid == before.to_string()
        && advertised_remote_oid == moved.to_string()));
    assert_eq!(
        std::fs::read_to_string(hook_input).unwrap(),
        format!("(delete) {} {MAIN_REF} {before}\n", "0".repeat(before.to_string().len()))
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), moved);
}

#[test]
fn ssh_refspec_push_uses_distinct_source_and_destination_with_expected_oid() {
    if isolated_ssh_test(
        "ssh_transport::ssh_refspec_push_uses_distinct_source_and_destination_with_expected_oid",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-refspec-push");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let destination = "refs/heads/published";
    fixture.remote.reference(destination, old, true, "fixture").unwrap();
    let new = advance_local(&fixture);
    let wrong = PushRefspecRequest {
        remote_name: "origin".to_owned(),
        source_branch: "main".to_owned(),
        destination_branch: "published".to_owned(),
        expected_remote_oid: Some(new.to_string()),
        no_verify: false,
    };
    let refused = push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &wrong,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::PushRejected { .. })));
    assert_eq!(fixture.remote.refname_to_id(destination).unwrap(), old);
    let expected = PushRefspecRequest { expected_remote_oid: Some(old.to_string()), ..wrong };
    let pushed = push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &expected,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(pushed.branch_name, "published");
    assert_eq!(pushed.advertised_remote_oid, Some(old.to_string()));
    assert_eq!(pushed.remote_oid, new.to_string());
    assert_eq!(fixture.remote.refname_to_id(destination).unwrap(), new);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn expected_oid_lease_refuses_a_remote_move_before_upload() {
    if isolated_ssh_test("ssh_transport::expected_oid_lease_refuses_a_remote_move_before_upload") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-lease-race");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let local = advance_local(&fixture);
    let moved = std::sync::Mutex::new(None);
    let result = push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &PushRefspecRequest {
            remote_name: "origin".to_owned(),
            source_branch: "main".to_owned(),
            destination_branch: "main".to_owned(),
            expected_remote_oid: Some(old.to_string()),
            no_verify: false,
        },
        &NoCredential,
        &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                let mut moved = moved.lock().unwrap();
                if moved.is_none() {
                    *moved = Some(fixture.advance_remote());
                }
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_err());
    let moved = moved.lock().unwrap().expect("checkpoint did not run");
    assert_ne!(moved, local);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), moved);
}

#[test]
fn ssh_push_and_delete_report_ignored_hook_warnings() {
    if isolated_ssh_test("ssh_transport::ssh_push_and_delete_report_ignored_hook_warnings") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-ignored-hook-warning");
    local_transport(&fixture);
    let hook = fixture.local.path().join("hooks/pre-push");
    std::fs::remove_file(&hook).unwrap();
    std::fs::write(&hook, b"").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
    let expected = vec![PushWarning::IgnoredHook { path: hook.to_string_lossy().into_owned() }];
    let new = advance_local(&fixture);
    let pushed = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(pushed.warnings, expected);
    allow_current_branch_deletion(&fixture);
    let deleted = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: Some(new.to_string()),
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(deleted.warnings, expected);
}

#[test]
fn ssh_push_reports_remote_hook_rejection() {
    if isolated_ssh_test("ssh_transport::ssh_push_reports_remote_hook_rejection") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-rejected");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    script(&fixture.remote.path().join("hooks/pre-receive"), "#!/bin/sh\nexit 1\n");
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::PushRejected { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn ssh_push_checkpoint_runs_before_the_user_pre_push_hook() {
    if isolated_ssh_test("ssh_transport::ssh_push_checkpoint_runs_before_the_user_pre_push_hook") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-user-hook");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let invoked = temp.path().join("user-hook-invoked");
    let hooks = temp.path().join("custom-hooks");
    std::fs::create_dir(&hooks).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    script(
        &hooks.join("pre-push"),
        &format!("#!/bin/sh\nprintf invoked > '{}'\nexit 1\n", invoked.display()),
    );
    let request = PushRequest {
        remote_name: "origin".to_owned(),
        branch_name: "main".to_owned(),
        force: false,
    };
    let refused = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                return Err(Error::Validation { reason: "checkpoint refused".to_owned() });
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert!(!invoked.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
    assert!(
        push_branch_with_checkpoint(
            fixture_path(&fixture),
            &request,
            &NoCredential,
            &|_| Ok(()),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert!(invoked.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn ssh_push_to_an_up_to_date_remote_still_takes_the_publication_checkpoint() {
    if isolated_ssh_test(
        "ssh_transport::ssh_push_to_an_up_to_date_remote_still_takes_the_publication_checkpoint",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-up-to-date");
    local_transport(&fixture);
    let new = advance_local(&fixture);
    let request = PushRequest {
        remote_name: "origin".to_owned(),
        branch_name: "main".to_owned(),
        force: false,
    };
    push_branch_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
    let publication_checkpoints = std::cell::Cell::new(0_usize);
    push_branch_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                publication_checkpoints.set(publication_checkpoints.get() + 1);
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(publication_checkpoints.get() >= 1);
    let refused = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                return Err(Error::Validation { reason: "checkpoint refused".to_owned() });
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
}

#[test]
fn user_hook_stderr_cannot_report_an_authentication_failure() {
    if isolated_ssh_test("ssh_transport::user_hook_stderr_cannot_report_an_authentication_failure")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-hook-stderr");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let hooks = temp.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    script(&hooks.join("pre-push"), "#!/bin/sh\nprintf 'permission denied\\n' >&2\nexit 1\n");
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::PushHookRejected { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn user_hook_stdout_cannot_report_an_authentication_failure() {
    if isolated_ssh_test("ssh_transport::user_hook_stdout_cannot_report_an_authentication_failure")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-hook-stdout");
    local_transport(&fixture);
    let hangup = script(
        &temp.path().join("hangup-ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n *git-upload-pack*) exec git-upload-pack '{}' ;;\n *git-receive-pack*) git-receive-pack '{}' < /dev/null; exit 0 ;;\nesac\nexit 1\n",
            fixture.remote.path().display(),
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", &hangup) };
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let hooks = temp.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    let ran = temp.path().join("hook-ran");
    script(
        &hooks.join("pre-push"),
        &format!(
            "#!/bin/sh\nprintf ran > '{}'\nprintf 'permission denied\\n'\nexit 0\n",
            ran.display()
        ),
    );
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(ran.exists());
    assert!(matches!(result, Err(Error::Transport { cause: TransportCause::Protocol, .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn linked_worktree_uses_common_pre_push_hook_and_remote_name() {
    if isolated_ssh_test("ssh_transport::linked_worktree_uses_common_pre_push_hook_and_remote_name")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-linked-hook");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let worktree = temp.path().join("linked");
    let added = Command::new("git")
        .arg("-C")
        .arg(fixture_path(&fixture))
        .arg("worktree")
        .arg("add")
        .arg("--detach")
        .arg(&worktree)
        .status()
        .unwrap();
    assert!(added.success());
    let linked = git2::Repository::open(&worktree).unwrap();
    assert_ne!(linked.path(), linked.commondir());
    let invoked = temp.path().join("hook-remote");
    script(
        &linked.commondir().join("hooks/pre-push"),
        &format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\nexit 1\n", invoked.display()),
    );
    let result = push_branch_with_checkpoint(
        worktree.to_str().unwrap(),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                let gates: Vec<_> = std::fs::read_dir(linked.commondir())
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .filter(|path| {
                        path.is_dir()
                            && path
                                .file_name()
                                .unwrap()
                                .to_string_lossy()
                                .starts_with("gitvane-hook-")
                    })
                    .collect();
                assert_eq!(gates.len(), 1);
                assert!(gates[0].join("pre-push").exists());
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(invoked).unwrap(), "origin");
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn disabled_hooks_path_allows_ssh_push() {
    if isolated_ssh_test("ssh_transport::disabled_hooks_path_allows_ssh_push") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-hooks-disabled");
    local_transport(&fixture);
    fixture.local.config().unwrap().set_str("core.hooksPath", "/dev/null").unwrap();
    let new = advance_local(&fixture);
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
}

#[test]
fn ssh_push_uses_remote_receivepack_configuration() {
    if isolated_ssh_test("ssh_transport::ssh_push_uses_remote_receivepack_configuration") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-receivepack");
    let invoked = temp.path().join("configured-receivepack");
    let advertised = temp.path().join("configured-uploadpack");
    let command = script(
        &temp.path().join("receivepack-ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n *custom-uploadpack*) printf invoked > '{}'; exec git-upload-pack '{}' ;;\n *custom-receivepack*) printf invoked > '{}'; exec git-receive-pack '{}' ;;\nesac\nexit 1\n",
            advertised.display(),
            fixture.remote.path().display(),
            invoked.display(),
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", command) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    fixture
        .local
        .config()
        .unwrap()
        .set_str("remote.origin.receivepack", "custom-receivepack")
        .unwrap();
    fixture
        .local
        .config()
        .unwrap()
        .set_str("remote.origin.uploadpack", "custom-uploadpack")
        .unwrap();
    let new = advance_local(&fixture);
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok());
    assert!(invoked.exists());
    assert!(advertised.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
}

#[test]
fn ssh_fetch_uses_remote_uploadpack_configuration() {
    if isolated_ssh_test("ssh_transport::ssh_fetch_uses_remote_uploadpack_configuration") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-uploadpack");
    let invoked = temp.path().join("configured-uploadpack");
    let command = script(
        &temp.path().join("uploadpack-ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n *custom-uploadpack*) printf '%s\\n' \"$*\" > '{}'; exec git-upload-pack '{}' ;;\nesac\nexit 1\n",
            invoked.display(),
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", command) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    fixture
        .local
        .config()
        .unwrap()
        .set_str("remote.origin.uploadpack", "custom-uploadpack")
        .unwrap();
    let new = fixture.advance_remote();
    let result = fetch_remote(
        fixture_path(&fixture),
        &request(),
        &NoCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok(), "{result:?}; upload-pack invocation: {:?}", std::fs::read(&invoked));
    assert!(invoked.exists());
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), new);
}

#[test]
fn silent_user_pre_push_hook_can_exceed_the_network_idle_timeout() {
    if isolated_ssh_test(
        "ssh_transport::silent_user_pre_push_hook_can_exceed_the_network_idle_timeout",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-slow-user-hook");
    local_transport(&fixture);
    let new = advance_local(&fixture);
    let hooks = temp.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    script(&hooks.join("pre-push"), "#!/bin/sh\nsleep 2\nexit 0\n");
    unsafe { std::env::set_var("GITVANE_GIT_SERVER_TIMEOUT_MS", "1000") };
    let started = std::time::Instant::now();
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok(), "{result:?}");
    assert!(started.elapsed().as_millis() >= 2000);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
}

#[test]
fn ssh_push_reports_non_fast_forward_after_advertisement_race() {
    if isolated_ssh_test(
        "ssh_transport::ssh_push_reports_non_fast_forward_after_advertisement_race",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-race");
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let competing = fixture.advance_remote();
    fixture.remote.reference("refs/heads/competing", competing, true, "fixture").unwrap();
    fixture.remote.reference(MAIN_REF, old, true, "fixture").unwrap();
    advance_local(&fixture);
    let script_path = script(
        &fixture.root().join("ssh-race"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n *git-upload-pack*) exec git-upload-pack '{}' ;;\n *git-receive-pack*) git --git-dir='{}' update-ref '{}' '{}'; exec git-receive-pack '{}' ;;\nesac\nexit 1\n",
            fixture.remote.path().display(),
            fixture.remote.path().display(),
            MAIN_REF,
            competing,
            fixture.remote.path().display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", script_path) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::PushNonFastForward { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), competing);
}

#[test]
fn match_user_port_and_identity_tokens_are_checked_before_transfer() {
    if isolated_ssh_test(
        "ssh_transport::match_user_port_and_identity_tokens_are_checked_before_transfer",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    repo.remote_set_url("origin", "ssh://git@example.test:2222/repository.git").unwrap();
    let ssh_directory = temp.path().join("home/.ssh");
    std::fs::create_dir(&ssh_directory).unwrap();
    let key = ssh_directory.join("git@example.test");
    std::fs::write(&key, "fixture").unwrap();
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 2222\\nidentityfile /default-key\\n'; exit 0 ;; *'-l git -p 2222 -G example.test'*) printf 'hostname example.test\\nuser git\\nport 2222\\nidentityfile {}/%%r@%%h\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser wrong\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
            ssh_directory.display(),
            invoked.display(),
        ),
    );
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
    std::fs::remove_file(key).unwrap();
    std::fs::remove_file(&invoked).unwrap();
    assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
    assert!(!invoked.exists());
}

#[test]
fn explicit_identity_equal_to_one_default_is_still_checked() {
    if isolated_ssh_test("ssh_transport::explicit_identity_equal_to_one_default_is_still_checked") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let missing = temp.path().join("missing-default-name");
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile {}\\nidentityfile /other-default\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile {}\\n'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
            missing.display(),
            missing.display(),
            invoked.display(),
        ),
    );
    assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
    assert!(!invoked.exists());
}

#[test]
fn stalled_ssh_fetch_times_out_and_kills_its_process_group() {
    if isolated_ssh_test("ssh_transport::stalled_ssh_fetch_times_out_and_kills_its_process_group") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let invoked = temp.path().join("invoked");
    let heartbeat = temp.path().join("heartbeat");
    let ssh = script(
        &temp.path().join("stall-ssh"),
        &format!(
            "#!/bin/sh\nprintf started > '{}'\nprintf tick > '{}'\n(sh -c 'while :; do printf tick >> \"{}\"; sleep 0.02; done') &\nwait\n",
            invoked.display(),
            heartbeat.display(),
            heartbeat.display()
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    unsafe { std::env::set_var("GITVANE_GIT_SERVER_TIMEOUT_MS", "200") };
    let start = std::time::Instant::now();
    let error = fetch(&repo).unwrap_err();
    assert!(matches!(error, Error::RemoteTransport { .. }));
    assert!(invoked.exists());
    assert!(start.elapsed().as_secs() < 3);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let stopped = std::fs::metadata(&heartbeat).unwrap().len();
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(std::fs::metadata(&heartbeat).unwrap().len(), stopped);
}

#[test]
fn ssh_pull_cancellation_stops_an_active_transfer() {
    if isolated_ssh_test("ssh_transport::ssh_pull_cancellation_stops_an_active_transfer") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-pull-cancel");
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    fixture.advance_remote();
    let old = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let invoked = temp.path().join("invoked");
    let ssh = script(
        &temp.path().join("cancel-ssh"),
        &format!("#!/bin/sh\nprintf started > '{}'\nsleep 10\n", invoked.display()),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    let start = std::time::Instant::now();
    let outcome = git_engine::pull_branch(
        fixture_path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &NoCredential,
        &|| invoked.exists(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(outcome.status, PullStatus::Cancelled);
    assert!(invoked.exists());
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
    assert!(start.elapsed().as_secs() < 3);
    let references: Vec<_> = fixture
        .local
        .references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_owned())
        .collect();
    assert!(references.len() >= 2);
    assert!(references.iter().all(|name| !name.starts_with("refs/gitvane/staging/")));
}

#[test]
fn configured_identity_is_checked_before_the_ssh_transfer() {
    if isolated_ssh_test("ssh_transport::configured_identity_is_checked_before_the_ssh_transfer") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let selected = temp.path().join("configured-identity");
    std::fs::write(&selected, "fixture").unwrap();
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\nidentityfile {}\\n'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
            selected.display(),
            invoked.display(),
        ),
    );
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
}

#[test]
fn missing_configured_identity_does_not_block_ssh_fallback() {
    if isolated_ssh_test("ssh_transport::missing_configured_identity_does_not_block_ssh_fallback") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let missing = temp.path().join("missing-identity");
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\nidentityfile {}\\n'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
            missing.display(),
            invoked.display(),
        ),
    );
    unsafe { std::env::set_var("SSH_AUTH_SOCK", temp.path().join("agent.sock")) };
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
}

#[test]
fn unusable_configured_identity_is_skipped_for_the_next_key() {
    if isolated_ssh_test("ssh_transport::unusable_configured_identity_is_skipped_for_the_next_key")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let directory = temp.path().join("directory-identity");
    std::fs::create_dir(&directory).unwrap();
    let unreadable = temp.path().join("unreadable-identity");
    std::fs::write(&unreadable, "fixture").unwrap();
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
    let usable = temp.path().join("usable-identity");
    std::fs::write(&usable, "fixture").unwrap();
    let listed = temp.path().join("listed-identities");
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; *'-G'*) cat '{}'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
            listed.display(),
            invoked.display()
        ),
    );
    let listing = |paths: &[&Path]| {
        let identities: String =
            paths.iter().map(|path| format!("identityfile {}\n", path.display())).collect();
        std::fs::write(&listed, format!("hostname example.test\nuser git\nport 22\n{identities}"))
            .unwrap();
    };
    listing(&[directory.as_path(), unreadable.as_path(), usable.as_path()]);
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
    std::fs::remove_file(&invoked).unwrap();
    listing(&[directory.as_path()]);
    assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
    assert!(!invoked.exists());
    if unsafe { libc::geteuid() } != 0 {
        listing(&[unreadable.as_path()]);
        assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
        assert!(!invoked.exists());
    }
    unsafe { std::env::set_var("SSH_AUTH_SOCK", temp.path().join("agent.sock")) };
    listing(&[directory.as_path()]);
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
}

#[test]
fn git_ssh_command_precedes_core_ssh_command() {
    if isolated_ssh_test("ssh_transport::git_ssh_command_precedes_core_ssh_command") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let environment_log = temp.path().join("environment-log");
    let config_log = temp.path().join("config-log");
    let git_ssh_log = temp.path().join("git-ssh-log");
    let environment_command = script(
        &temp.path().join("environment-ssh"),
        &format!("#!/bin/sh\nprintf called >> '{}'\nexit 1\n", environment_log.display()),
    );
    let config_command = script(
        &temp.path().join("config-ssh"),
        &format!("#!/bin/sh\nprintf called >> '{}'\nexit 1\n", config_log.display()),
    );
    let git_ssh_command = script(
        &temp.path().join("git-ssh"),
        &format!("#!/bin/sh\nprintf called >> '{}'\nexit 1\n", git_ssh_log.display()),
    );
    repo.config().unwrap().set_str("core.sshCommand", config_command.to_str().unwrap()).unwrap();
    unsafe { std::env::set_var("GIT_SSH_COMMAND", &environment_command) };
    unsafe { std::env::set_var("GIT_SSH", git_ssh_command) };
    assert!(fetch(&repo).is_err());
    assert!(!std::fs::read_to_string(&environment_log).unwrap().is_empty());
    assert!(!config_log.exists());
    assert!(!git_ssh_log.exists());
    unsafe { std::env::remove_var("GIT_SSH_COMMAND") };
    assert!(fetch(&repo).is_err());
    assert!(!std::fs::read_to_string(&config_log).unwrap().is_empty());
    assert!(!git_ssh_log.exists());
}

#[test]
fn team_document_push_honours_the_callers_ssh_command() {
    if isolated_ssh_test("ssh_transport::team_document_push_honours_the_callers_ssh_command") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let path = repo.workdir().unwrap().to_str().unwrap();
    let invoked = temp.path().join("caller-ssh-log");
    let command = script(
        &temp.path().join("caller-ssh"),
        &format!("#!/bin/sh\nprintf called >> '{}'\nexit 1\n", invoked.display()),
    );
    git_engine::publish_team_document(path, "review-graph", "peer-a", b"update").unwrap();
    let parameters = format!("'core.sshCommand={}'", command.display());
    unsafe { std::env::set_var("GIT_CONFIG_PARAMETERS", parameters) };
    assert!(
        git_engine::push_team_document(
            path,
            "origin",
            "review-graph",
            "peer-a",
            &NoCredential,
            &|_| Ok(()),
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "called");
}

#[test]
fn encrypted_key_uses_ssh_askpass_without_copying_git_askpass() {
    if isolated_ssh_test(
        "ssh_transport::encrypted_key_uses_ssh_askpass_without_copying_git_askpass",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let key = temp.path().join("encrypted-identity");
    let generated = std::process::Command::new("ssh-keygen")
        .arg("-q")
        .arg("-t")
        .arg("ed25519")
        .arg("-N")
        .arg("fixture-passphrase")
        .arg("-f")
        .arg(&key)
        .status()
        .unwrap();
    assert!(generated.success());
    let log = temp.path().join("unlocked");
    let askpass =
        script(&temp.path().join("askpass"), "#!/bin/sh\nprintf 'fixture-passphrase\\n'\n");
    let ssh = script(
        &temp.path().join("askpass-ssh"),
        &format!(
            "#!/bin/sh\nif [ \"$SSH_ASKPASS_REQUIRE\" = force ] || [ -n \"$DISPLAY\" ]; then pass=$(\"$SSH_ASKPASS\" 'Key passphrase'); fi\nif ssh-keygen -y -P \"$pass\" -f '{}' >/dev/null 2>&1; then printf unlocked >> '{}'; fi\nexit 1\n",
            key.display(),
            log.display(),
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_ASKPASS", &askpass) };
    assert!(fetch(&repo).is_err());
    assert!(!log.exists());
    unsafe { std::env::remove_var("GIT_ASKPASS") };
    unsafe { std::env::set_var("SSH_ASKPASS", askpass) };
    unsafe { std::env::set_var("SSH_ASKPASS_REQUIRE", "force") };
    assert!(fetch(&repo).is_err());
    assert!(!std::fs::read_to_string(log).unwrap().is_empty());
}

#[test]
fn credential_source_can_veto_ssh_before_the_cli_runs() {
    if isolated_ssh_test("ssh_transport::credential_source_can_veto_ssh_before_the_cli_runs") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let invoked = temp.path().join("invoked");
    let ssh = script(
        &temp.path().join("veto-ssh"),
        &format!("#!/bin/sh\nprintf invoked > '{}'\nexit 1\n", invoked.display()),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    let result = fetch_remote(
        repo.workdir().unwrap().to_str().unwrap(),
        &FetchRequest {
            remote_name: "origin".to_owned(),
            refspecs: vec![FETCH_REFSPEC.to_owned()],
            prune: false,
            download_tags: false,
        },
        &RefusingCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::MissingCredential { .. })));
    assert!(!invoked.exists());
}

#[test]
fn agent_policy_uses_the_system_ssh_with_the_pinned_socket_over_the_user_ssh_command() {
    if isolated_ssh_test(
        "ssh_transport::agent_policy_uses_the_system_ssh_with_the_pinned_socket_over_the_user_ssh_command",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-agent-policy");
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    let blocked = temp.path().join("blocked-command");
    let configured = script(
        &temp.path().join("configured-ssh"),
        &format!("#!/bin/sh\nprintf invoked > '{}'\nexit 1\n", blocked.display()),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", configured) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    let socket = temp.path().join("agent.sock");
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &socket) };
    let used = temp.path().join("agent-used");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\n[ \"$SSH_AUTH_SOCK\" = '{}' ] || exit 1\nprintf invoked > '{}'\nexec git-upload-pack '{}'\n",
            socket.display(),
            used.display(),
            fixture.remote.path().display()
        ),
    );
    let result = fetch_remote(
        fixture_path(&fixture),
        &request(),
        &AgentCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok());
    assert!(used.exists());
    assert!(!blocked.exists());
}

#[test]
fn agent_policy_preserves_required_host_configuration() {
    if isolated_ssh_test("ssh_transport::agent_policy_preserves_required_host_configuration") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-agent-host-config");
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    let ssh_directory = temp.path().join("home/.ssh");
    std::fs::create_dir(&ssh_directory).unwrap();
    let config = ssh_directory.join("config");
    let key = temp.path().join("required-key");
    std::fs::write(&key, "fixture").unwrap();
    std::fs::write(&config, format!("Host example.test\n  HostName required.example.test\n  IdentityFile {}\n  IdentitiesOnly yes\n", key.display())).unwrap();
    let socket = temp.path().join("agent.sock");
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &socket) };
    let used = temp.path().join("host-config-used");
    let resolved = temp.path().join("host-config-resolved");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*|*'IdentityFile=none'*|*'IdentitiesOnly=no'*) exit 1 ;; esac\n/usr/bin/ssh -G -F '{}' \"$@\" > '{}' || exit 1\ngrep -Fqx 'hostname required.example.test' '{}' || exit 1\ngrep -Fqx 'identityfile {}' '{}' || exit 1\ngrep -Fqx 'identitiesonly yes' '{}' || exit 1\nprintf invoked > '{}'\nexec git-upload-pack '{}'\n",
            config.display(),
            resolved.display(),
            resolved.display(),
            key.display(),
            resolved.display(),
            resolved.display(),
            used.display(),
            fixture.remote.path().display()
        ),
    );
    let result = fetch_remote(
        fixture_path(&fixture),
        &request(),
        &AgentCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok(), "{result:?}");
    assert!(used.exists());
}

#[test]
fn stopped_ssh_group_returns_without_hanging() {
    if isolated_ssh_test("ssh_transport::stopped_ssh_group_returns_without_hanging") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let ssh = script(&temp.path().join("stopped-ssh"), "#!/bin/sh\nkill -STOP 0\nsleep 10\n");
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    let start = std::time::Instant::now();
    let result = fetch(&repo);
    assert!(
        matches!(result, Err(Error::RemoteTransport { reason }) if reason == "SSH transport command stopped")
    );
    assert!(start.elapsed().as_secs() < 3);
}

#[test]
fn identity_expansions_are_left_for_ssh_to_resolve() {
    if isolated_ssh_test("ssh_transport::identity_expansions_are_left_for_ssh_to_resolve") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let selected = temp.path().join("identity");
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; *'-G'*) cat '{}'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
            selected.display(),
            invoked.display()
        ),
    );
    std::fs::write(&selected, "hostname example.test\nuser git\nport 22\nidentityfile %u\n")
        .unwrap();
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
    std::fs::remove_file(&invoked).unwrap();
    std::fs::write(
        &selected,
        "hostname example.test\nuser git\nport 22\nidentityfile ${HOME}/.ssh/key\n",
    )
    .unwrap();
    assert!(fetch(&repo).is_err());
    assert_eq!(std::fs::read_to_string(&invoked).unwrap(), "invoked");
}

#[test]
fn identity_home_token_uses_account_home_instead_of_environment_home() {
    if isolated_ssh_test(
        "ssh_transport::identity_home_token_uses_account_home_instead_of_environment_home",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let unique = temp.path().file_name().unwrap().to_str().unwrap();
    let environment_key = temp.path().join("home").join(unique);
    std::fs::write(&environment_key, "fixture").unwrap();
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile %%d/{}\\n'; exit 0 ;; esac\nprintf invoked > '{}'\nexit 1\n",
            unique,
            invoked.display()
        ),
    );
    assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
    assert!(!invoked.exists());
}

#[test]
fn identity_tilde_uses_account_home_instead_of_environment_home() {
    if isolated_ssh_test(
        "ssh_transport::identity_tilde_uses_account_home_instead_of_environment_home",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let unique = temp.path().file_name().unwrap().to_str().unwrap();
    std::fs::write(temp.path().join("home").join(unique), "fixture").unwrap();
    let invoked = temp.path().join("invoked");
    script(
        &temp.path().join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser git\\nport 22\\nidentityfile ~/{}\\n'; exit 0 ;; esac\nprintf invoked > '{}'\nexit 1\n",
            unique,
            invoked.display()
        ),
    );
    assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
    assert!(!invoked.exists());
}

#[test]
fn multiple_push_urls_are_refused_before_any_upload() {
    if isolated_ssh_test("ssh_transport::multiple_push_urls_are_refused_before_any_upload") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-multiple-pushurls");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let path = fixture_path(&fixture);
    let add = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .arg("config")
        .arg("--add")
        .arg("remote.origin.pushurl")
        .arg(REMOTE_URL)
        .status()
        .unwrap();
    assert!(add.success());
    let add = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .arg("config")
        .arg("--add")
        .arg("remote.origin.pushurl")
        .arg("git@other.test:other.git")
        .status()
        .unwrap();
    assert!(add.success());
    let result = push_branch_with_checkpoint(
        path,
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::RemoteTransport { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn https_remote_with_multiple_push_urls_never_spawns_git() {
    if isolated_ssh_test("ssh_transport::https_remote_with_multiple_push_urls_never_spawns_git") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("https-multiple-pushurls");
    let mut config = fixture.local.config().unwrap();
    config.set_str("remote.origin.url", "https://127.0.0.1:1/repository.git").unwrap();
    config.set_str("remote.origin.pushurl", "https://127.0.0.1:1/repository.git").unwrap();
    config
        .set_multivar("remote.origin.pushurl", "^$", "https://127.0.0.1:2/repository.git")
        .unwrap();
    let mut count = 0;
    config.multivar("remote.origin.pushurl", None).unwrap().for_each(|_| count += 1).unwrap();
    assert_eq!(count, 2);
    drop(config);
    advance_local(&fixture);
    let invoked = temp.path().join("git-invoked");
    script(
        &temp.path().join("git"),
        &format!("#!/bin/sh\nprintf invoked > '{}'\nexit 1\n", invoked.display()),
    );
    let fetched = fetch_remote(
        fixture_path(&fixture),
        &request(),
        &RefusingCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(fetched.is_err());
    let pushed = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &RefusingCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(pushed.is_err());
    assert!(!invoked.exists());
}

#[test]
fn multiple_remote_urls_are_refused_before_any_upload() {
    if isolated_ssh_test("ssh_transport::multiple_remote_urls_are_refused_before_any_upload") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-multiple-urls");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let added = Command::new("git")
        .arg("-C")
        .arg(fixture_path(&fixture))
        .arg("config")
        .arg("--add")
        .arg("remote.origin.url")
        .arg("git@other.test:other.git")
        .status()
        .unwrap();
    assert!(added.success());
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(
        matches!(result, Err(Error::RemoteTransport { reason }) if reason == "SSH push has multiple configured push URLs")
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn empty_push_url_falls_back_to_both_remote_urls() {
    if isolated_ssh_test("ssh_transport::empty_push_url_falls_back_to_both_remote_urls") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-empty-pushurl");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let mut config = fixture.local.config().unwrap();
    config.set_multivar("remote.origin.url", "^$", "git@other.test:other.git").unwrap();
    config.set_str("remote.origin.pushurl", "").unwrap();
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(
        matches!(result, Err(Error::RemoteTransport { reason }) if reason == "SSH push has multiple configured push URLs")
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn fetch_authorizes_the_first_rewritten_remote_url() {
    if isolated_ssh_test("ssh_transport::fetch_authorizes_the_first_rewritten_remote_url") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-first-fetch-url");
    let transport = local_transport(&fixture);
    let wrapper = script(
        &temp.path().join("first-only-ssh"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *example.test*) exec '{}' \"$@\" ;; esac\nexit 1\n",
            transport.display()
        ),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", wrapper) };
    fixture.local.remote_set_url("origin", "alias:repository.git").unwrap();
    let mut config = fixture.local.config().unwrap();
    config.set_str("url.git@example.test:.insteadOf", "alias:").unwrap();
    config.set_multivar("remote.origin.url", "^$", "git@other.test:other.git").unwrap();
    let expected = fixture.advance_remote();
    let (authorized, received) = mpsc::channel();
    let source = SignallingCredential { authorized: Mutex::new(authorized) };
    let result = fetch_remote(
        fixture_path(&fixture),
        &request(),
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok());
    assert_eq!(received.recv().unwrap(), REMOTE_URL);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), expected);
}

#[test]
fn caller_hooks_path_runs_pre_push_hook_before_ssh_upload() {
    if isolated_ssh_test("ssh_transport::caller_hooks_path_runs_pre_push_hook_before_ssh_upload") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-caller-hooks-path");
    local_transport(&fixture);
    let hooks = temp.path().join("caller-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let marker = temp.path().join("caller-hook-ran");
    script(
        &hooks.join("pre-push"),
        &format!("#!/bin/sh\nprintf ran > '{}'\nexit 1\n", marker.display()),
    );
    unsafe { std::env::set_var("GIT_CONFIG_COUNT", "1") };
    unsafe { std::env::set_var("GIT_CONFIG_KEY_0", "core.hooksPath") };
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", &hooks) };
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(result, Err(Error::PushHookRejected { .. })));
    assert!(marker.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn caller_hooks_path_runs_pre_push_hook_before_local_upload() {
    if isolated_ssh_test("ssh_transport::caller_hooks_path_runs_pre_push_hook_before_local_upload")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("local-caller-hooks-path");
    let hooks = temp.path().join("caller-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let marker = temp.path().join("local-hook-ran");
    script(
        &hooks.join("pre-push"),
        &format!("#!/bin/sh\nprintf ran > '{}'\nexit 1\n", marker.display()),
    );
    unsafe { std::env::set_var("GIT_CONFIG_COUNT", "1") };
    unsafe { std::env::set_var("GIT_CONFIG_KEY_0", "core.hooksPath") };
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", &hooks) };
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(result, Err(Error::PushHookRejected { .. })));
    assert!(marker.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn caller_remote_url_selects_ssh_for_fetch_push_and_delete() {
    if isolated_ssh_test("ssh_transport::caller_remote_url_selects_ssh_for_fetch_push_and_delete") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-caller-remote-url");
    unsafe { std::env::set_var("GIT_CONFIG_COUNT", "1") };
    unsafe {
        std::env::set_var("GIT_CONFIG_KEY_0", "url.git@example.test:repository.git.insteadOf")
    };
    let original_url = fixture.local.find_remote("origin").unwrap().url().unwrap().to_owned();
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", original_url) };
    let stock = Command::new("git")
        .arg("-C")
        .arg(fixture_path(&fixture))
        .args(["remote", "get-url", "origin"])
        .output()
        .unwrap();
    assert!(stock.status.success());
    assert_eq!(String::from_utf8(stock.stdout).unwrap().trim_end(), REMOTE_URL);
    let fetch = fetch_remote(
        fixture_path(&fixture),
        &request(),
        &RefusingCredential,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(fetch, Err(Error::MissingCredential { .. })));
    advance_local(&fixture);
    let push = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &RefusingCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(push, Err(Error::MissingCredential { .. })));
    let delete = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: Some(fixture.remote.refname_to_id(MAIN_REF).unwrap().to_string()),
        },
        &RefusingCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(delete, Err(Error::MissingCredential { .. })));
}

#[test]
fn push_authorizes_the_push_instead_of_url() {
    if isolated_ssh_test("ssh_transport::push_authorizes_the_push_instead_of_url") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-rewritten-push-url");
    local_transport(&fixture);
    fixture.local.remote_set_url("origin", "alias:repository.git").unwrap();
    fixture
        .local
        .config()
        .unwrap()
        .set_str("url.git@example.test:.pushInsteadOf", "alias:")
        .unwrap();
    let expected = advance_local(&fixture);
    let (authorized, received) = mpsc::channel();
    let source = SignallingCredential { authorized: Mutex::new(authorized) };
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok());
    assert_eq!(received.recv().unwrap(), REMOTE_URL);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), expected);
}

#[test]
fn single_push_url_overrides_multiple_fetch_urls() {
    if isolated_ssh_test("ssh_transport::single_push_url_overrides_multiple_fetch_urls") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-one-push-url");
    local_transport(&fixture);
    let mut config = fixture.local.config().unwrap();
    config.set_multivar("remote.origin.url", "^$", "git@other.test:other.git").unwrap();
    config.set_str("remote.origin.pushurl", REMOTE_URL).unwrap();
    let new = advance_local(&fixture);
    let result = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(result.is_ok());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
}

const SSH_TAG_NAME: &str = "ssh-transport-tag";
const SSH_TAG_ALREADY_EXISTS: &str = "already exists";

#[test]
fn ssh_tag_push_uses_the_tag_refspec_not_a_branch_refspec() {
    if isolated_ssh_test("ssh_transport::ssh_tag_push_uses_the_tag_refspec_not_a_branch_refspec") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-tag-refspec");
    local_transport(&fixture);
    let local_head = fixture.local.head().unwrap().target().unwrap();
    let commit = fixture.local.find_commit(local_head).unwrap();
    fixture.local.tag_lightweight(SSH_TAG_NAME, commit.as_object(), false).unwrap();
    let request = PushRefspecRequest {
        remote_name: "origin".to_owned(),
        source_branch: SSH_TAG_NAME.to_owned(),
        destination_branch: SSH_TAG_NAME.to_owned(),
        expected_remote_oid: None,
        no_verify: false,
    };

    let outcome = push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("a tag push over ssh must resolve the tag refspec, not a branch refspec");

    assert_eq!(outcome.branch_name, SSH_TAG_NAME);
    assert_eq!(
        fixture.remote.refname_to_id(&format!("refs/tags/{SSH_TAG_NAME}")).unwrap(),
        local_head
    );
    assert!(fixture.remote.find_reference(&format!("refs/heads/{SSH_TAG_NAME}")).is_err());
}

#[test]
fn ssh_no_verify_skips_the_user_hook_but_keeps_the_upload_fence() {
    if isolated_ssh_test(
        "ssh_transport::ssh_no_verify_skips_the_user_hook_but_keeps_the_upload_fence",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-no-verify-fence");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let new = advance_local(&fixture);
    let invoked = temp.path().join("user-hook-invoked");
    let hooks = temp.path().join("custom-hooks");
    std::fs::create_dir(&hooks).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    script(
        &hooks.join("pre-push"),
        &format!("#!/bin/sh\nprintf invoked > '{}'\nexit 1\n", invoked.display()),
    );
    let request = PushRefspecRequest {
        remote_name: "origin".to_owned(),
        source_branch: "main".to_owned(),
        destination_branch: "main".to_owned(),
        expected_remote_oid: Some(old.to_string()),
        no_verify: true,
    };
    let refused = push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                return Err(Error::Validation { reason: "checkpoint refused".to_owned() });
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
    push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!invoked.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
}

#[test]
fn ssh_tag_push_is_refused_when_the_remote_tag_differs_without_force() {
    if isolated_ssh_test(
        "ssh_transport::ssh_tag_push_is_refused_when_the_remote_tag_differs_without_force",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-tag-refused");
    local_transport(&fixture);
    let base = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference(&format!("refs/tags/{SSH_TAG_NAME}"), base, false, "").unwrap();
    let local = advance_local(&fixture);
    let commit = fixture.local.find_commit(local).unwrap();
    fixture.local.tag_lightweight(SSH_TAG_NAME, commit.as_object(), false).unwrap();
    let request = PushRefspecRequest {
        remote_name: "origin".to_owned(),
        source_branch: SSH_TAG_NAME.to_owned(),
        destination_branch: SSH_TAG_NAME.to_owned(),
        expected_remote_oid: None,
        no_verify: false,
    };

    let error = push_refspec_with_checkpoint(
        fixture_path(&fixture),
        &request,
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a non-force ssh tag push must be refused when the remote tag differs");

    match error {
        Error::PushRejected { remote_name, rejections } => {
            assert_eq!(remote_name, "origin");
            assert_eq!(rejections.len(), 1);
            assert_eq!(rejections[0].ref_name, format!("refs/tags/{SSH_TAG_NAME}"));
            assert_eq!(rejections[0].reason, SSH_TAG_ALREADY_EXISTS);
        }
        other => panic!("expected a typed tag-exists rejection, got {other}"),
    }
    assert_eq!(fixture.remote.refname_to_id(&format!("refs/tags/{SSH_TAG_NAME}")).unwrap(), base);
}

#[test]
fn ssh_progress_resets_the_idle_timeout() {
    if isolated_ssh_test("ssh_transport::ssh_progress_resets_the_idle_timeout") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let ssh = script(
        &temp.path().join("progress-ssh"),
        "#!/bin/sh\nfor tick in 1 2 3 4 5 6; do printf '.' >&2; sleep 0.06; done\nexit 1\n",
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    unsafe { std::env::set_var("GITVANE_GIT_SERVER_TIMEOUT_MS", "100") };
    let started = std::time::Instant::now();
    let error = fetch(&repo).unwrap_err();
    assert!(started.elapsed().as_millis() >= 300);
    assert!(matches!(error, Error::Transport { cause: TransportCause::Protocol, .. }));
}

#[test]
fn interactive_ssh_prompt_is_not_killed_by_the_idle_timeout() {
    if isolated_ssh_test("ssh_transport::interactive_ssh_prompt_is_not_killed_by_the_idle_timeout")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let prompted = temp.path().join("prompted");
    let ssh = script(
        &temp.path().join("interactive-ssh"),
        &format!("#!/bin/sh\nprintf prompted > '{}'\nsleep 0.4\nexit 1\n", prompted.display()),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    unsafe { std::env::set_var("GITVANE_GIT_SERVER_TIMEOUT_MS", "100") };
    let started = std::time::Instant::now();
    let result = fetch_remote(
        repo.workdir().unwrap().to_str().unwrap(),
        &FetchRequest {
            remote_name: "origin".to_owned(),
            refspecs: vec![FETCH_REFSPEC.to_owned()],
            prune: false,
            download_tags: false,
        },
        &InteractiveCredential,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(prompted.exists());
    assert!(started.elapsed().as_millis() >= 400);
    assert!(matches!(result, Err(Error::Transport { cause: TransportCause::Protocol, .. })));
}

#[test]
fn remote_stderr_cannot_choose_the_local_error_type() {
    if isolated_ssh_test("ssh_transport::remote_stderr_cannot_choose_the_local_error_type") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let ssh = script(
        &temp.path().join("remote-error-ssh"),
        "#!/bin/sh\nprintf 'remote: permission denied\\nHost key verification failed.\\n' >&2\nexit 1\n",
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    assert!(matches!(fetch(&repo), Err(Error::Transport { cause: TransportCause::HostKey, .. })));
}

fn assert_ssh_transport_cause(script_body: &str, expected_code: &str) {
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let ssh = script(&temp.path().join("failure-ssh"), script_body);
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    let error = fetch(&repo).unwrap_err();
    assert_eq!(error.code(), expected_code);
    assert!(error.to_string().contains("example.test"));
}

#[test]
fn ssh_failures_keep_distinct_causes() {
    if isolated_ssh_test("ssh_transport::ssh_failures_keep_distinct_causes") {
        return;
    }
    assert_ssh_transport_cause(
        "#!/bin/sh\nprintf 'ssh: Could not resolve hostname example.test\\n' >&2\nexit 1\n",
        "transport_dns",
    );
    assert_ssh_transport_cause(
        "#!/bin/sh\nprintf 'ssh: Connection refused\\n' >&2\nexit 1\n",
        "transport_connection_refused",
    );
    assert_ssh_transport_cause(
        "#!/bin/sh\nprintf 'ssh: Network is unreachable\\n' >&2\nexit 1\n",
        "transport_unreachable",
    );
    assert_ssh_transport_cause(
        "#!/bin/sh\nprintf 'Permission denied (publickey).\\n' >&2\nexit 1\n",
        "authentication",
    );
    assert_ssh_transport_cause(
        "#!/bin/sh\nprintf 'fatal: Could not read from remote repository.\\n' >&2\nexit 1\n",
        "transport_protocol",
    );
}

use common::terminal_sync::{publish, wait_child, wait_child_until, wait_stopped};
#[cfg(target_os = "macos")]
use common::terminal_sync::{wait_for_file, wait_for_file_until};

const TERMINAL_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
const TERMINAL_IDLE_TIMEOUT_ENV: &str = "100";
const TERMINAL_SUPERVISOR_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const TERMINAL_PASSPHRASE: &[u8] = b"fixture-passphrase\n";

fn close_terminal_on_exec(descriptor: i32) {
    let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
    assert!(flags >= 0);
    assert_eq!(unsafe { libc::fcntl(descriptor, libc::F_SETFD, flags | libc::FD_CLOEXEC) }, 0);
}

struct TerminalProcessGroups {
    root: PathBuf,
    session: i32,
    armed: bool,
}

impl TerminalProcessGroups {
    fn new(root: &Path, session: u32) -> Self {
        Self { root: root.to_owned(), session: i32::try_from(session).unwrap(), armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TerminalProcessGroups {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for name in ["ssh-group", "worker-group", "helper-group"] {
            let path = self.root.join(name);
            match std::fs::read_to_string(&path) {
                Ok(value) => {
                    let group = value.parse::<i32>().unwrap();
                    assert!(group > 0);
                    unsafe { libc::kill(-group, libc::SIGKILL) };
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("cannot read {}: {error}", path.display()),
            }
        }
        unsafe { libc::kill(-self.session, libc::SIGKILL) };
    }
}

#[test]
fn interactive_ssh_reads_a_passphrase_from_a_controlling_tty() {
    if isolated_ssh_test("ssh_transport::interactive_ssh_reads_a_passphrase_from_a_controlling_tty")
    {
        return;
    }
    if let Some(root) = std::env::var_os("GITVANE_TEST_TTY_CHILD") {
        let root = PathBuf::from(root);
        let _environment = Environment::new(&root);
        let repo = repository(&root);
        let prompted = root.join("prompted");
        let answered = root.join("answered");
        let release = root.join("release");
        let ssh = script(
            &root.join("tty-ssh"),
            &format!(
                "#!/bin/sh\nprintf 'ready\\n' > '{}'\nprintf 'Passphrase: ' > /dev/tty\nread answer < /dev/tty\n[ \"$answer\" = fixture-passphrase ] || exit 2\nprintf 'ready\\n' > '{}'\nread release < '{}' || exit 3\n[ \"$release\" = ready ] || exit 3\nexit 1\n",
                prompted.display(),
                answered.display(),
                release.display()
            ),
        );
        unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
        unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
        unsafe { std::env::set_var("GITVANE_GIT_SERVER_TIMEOUT_MS", TERMINAL_IDLE_TIMEOUT_ENV) };
        let terminal = File::open("/dev/tty").unwrap();
        let worker_group = unsafe { libc::getpgrp() };
        let waiting_since = std::cell::Cell::new(None::<std::time::Instant>);
        let expired = std::cell::Cell::new(false);
        let released = std::cell::Cell::new(false);
        let result = fetch_remote_with_checkpoint(
            repo.workdir().unwrap().to_str().unwrap(),
            &request(),
            &InteractiveCredential,
            &|_| {
                let foreground = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
                assert!(foreground > 0);
                if foreground == worker_group || released.get() {
                    return Ok(());
                }
                if let Some(started) = waiting_since.get() {
                    if expired.get() {
                        notify_job_control(&release);
                        released.set(true);
                    } else if started.elapsed() >= TERMINAL_IDLE_TIMEOUT {
                        expired.set(true);
                    }
                } else {
                    publish(&root.join("ssh-group"), foreground.to_string().as_bytes());
                    wait_for_job_control(&answered);
                    waiting_since.set(Some(std::time::Instant::now()));
                }
                Ok(())
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        assert!(waiting_since.get().is_some());
        assert!(expired.get());
        assert!(released.get());
        assert!(matches!(result, Err(Error::Transport { cause: TransportCause::Protocol, .. })));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let child_root = temp.path().join("child");
    std::fs::create_dir(&child_root).unwrap();
    let _events = job_control_events(&child_root, &["prompted", "answered", "release"]);
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    close_terminal_on_exec(master);
    close_terminal_on_exec(slave);
    let output = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    let error = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    assert!(output >= 0 && error >= 0);
    let mut child_command = Command::new(std::env::current_exe().unwrap());
    child_command
        .arg("--exact")
        .arg("ssh_transport::interactive_ssh_reads_a_passphrase_from_a_controlling_tty")
        .arg("--nocapture")
        .env("GITVANE_TEST_TTY_CHILD", &child_root)
        .stdin(unsafe { Stdio::from(File::from_raw_fd(slave)) })
        .stdout(unsafe { Stdio::from(File::from_raw_fd(output)) })
        .stderr(unsafe { Stdio::from(File::from_raw_fd(error)) });
    unsafe {
        child_command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            rustix::process::ioctl_tiocsctty(std::os::fd::BorrowedFd::borrow_raw(0))?;
            Ok(())
        });
    }
    let deadline = std::time::Instant::now() + TERMINAL_SUPERVISOR_TIMEOUT;
    let child = child_command.spawn().unwrap();
    let mut cleanup = TerminalProcessGroups::new(&child_root, child.id());
    let mut terminal = unsafe { File::from_raw_fd(master) };
    wait_for_job_control_until(&child_root.join("prompted"), deadline);
    terminal.write_all(TERMINAL_PASSPHRASE).unwrap();
    let status = wait_child_until(child, deadline);
    assert!(status.success(), "PTY child failed: {status}\n{}", pty_output(&terminal));
    cleanup.disarm();
}

#[cfg(target_os = "macos")]
#[test]
fn interactive_ssh_grandchild_stopped_before_handoff_completes() {
    if isolated_ssh_test(
        "ssh_transport::interactive_ssh_grandchild_stopped_before_handoff_completes",
    ) {
        return;
    }
    const STAGE: &str = "GITVANE_TEST_GRANDCHILD_HANDOFF_ROOT";
    const SSH_STAGE: &str = "GITVANE_TEST_GRANDCHILD_HANDOFF_SSH";
    const OBSERVER_STAGE: &str = "GITVANE_TEST_GRANDCHILD_HANDOFF_OBSERVER";
    if std::env::var_os(OBSERVER_STAGE).is_some() {
        let root = PathBuf::from(std::env::var_os(STAGE).unwrap());
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ssh_transport::interactive_ssh_grandchild_stopped_before_handoff_completes",
                "--nocapture",
            ])
            .env_remove(OBSERVER_STAGE)
            .env(SSH_STAGE, "1")
            .spawn()
            .unwrap();
        wait_stopped(i32::try_from(child.id()).unwrap(), libc::SIGTTIN, false);
        publish(&root.join("ssh-stopped"), b"ready");
        assert!(wait_child(child).success());
        return;
    }
    if std::env::var_os(SSH_STAGE).is_some() {
        let root = PathBuf::from(std::env::var_os(STAGE).unwrap());
        unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
        publish(&root.join("ssh-pid"), std::process::id().to_string().as_bytes());
        publish(&root.join("ssh-group"), unsafe { libc::getpgrp() }.to_string().as_bytes());
        let mut terminal = File::open("/dev/tty").unwrap();
        let mut answer = [0_u8; b"fixture-passphrase\n".len()];
        terminal.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"fixture-passphrase\n");
        publish(&root.join("ssh-completed"), b"completed");
        return;
    }
    if let Some(root) = std::env::var_os(STAGE) {
        let root = PathBuf::from(root);
        let _environment = Environment::new(&root);
        let repo = repository(&root);
        let pid_file = root.join("ssh-pid");
        let completed = root.join("ssh-completed");
        unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
        let executable = std::env::current_exe().unwrap();
        let ssh = script(
            &root.join("grandchild-ssh"),
            &format!(
                "#!/bin/sh\n{OBSERVER_STAGE}=1 exec '{}' --exact ssh_transport::interactive_ssh_grandchild_stopped_before_handoff_completes --nocapture\n",
                executable.display()
            ),
        );
        unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
        unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
        let observed = std::cell::Cell::new(false);
        let result = fetch_remote_with_checkpoint(
            repo.workdir().unwrap().to_str().unwrap(),
            &request(),
            &InteractiveCredential,
            &|_| {
                if observed.replace(true) {
                    return Ok(());
                }
                wait_for_file(&root.join("ssh-stopped"));
                let raw_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
                let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
                let info_bytes = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
                assert_eq!(
                    unsafe {
                        libc::proc_pidinfo(
                            raw_pid,
                            libc::PROC_PIDTBSDINFO,
                            0,
                            (&mut info as *mut libc::proc_bsdinfo).cast(),
                            info_bytes,
                        )
                    },
                    info_bytes
                );
                assert_eq!(info.pbi_status, libc::SSTOP);
                assert_eq!(info.pbi_xstatus, libc::SIGTTIN as u32);
                let mut leader = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
                assert_eq!(
                    unsafe {
                        libc::proc_pidinfo(
                            info.pbi_pgid as i32,
                            libc::PROC_PIDTBSDINFO,
                            0,
                            (&mut leader as *mut libc::proc_bsdinfo).cast(),
                            info_bytes,
                        )
                    },
                    info_bytes
                );
                assert_ne!(leader.pbi_status, libc::SSTOP);
                publish(&root.join("stop-verified"), b"ready");
                Ok(())
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        assert!(observed.get());
        assert!(completed.exists());
        assert!(matches!(result, Err(Error::Transport { cause: TransportCause::Protocol, .. })));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("child");
    std::fs::create_dir(&root).unwrap();
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    close_terminal_on_exec(master);
    close_terminal_on_exec(slave);
    let output = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    let error = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    assert!(output >= 0 && error >= 0);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--exact")
        .arg("ssh_transport::interactive_ssh_grandchild_stopped_before_handoff_completes")
        .arg("--nocapture")
        .env(STAGE, &root)
        .stdin(unsafe { Stdio::from(File::from_raw_fd(slave)) })
        .stdout(unsafe { Stdio::from(File::from_raw_fd(output)) })
        .stderr(unsafe { Stdio::from(File::from_raw_fd(error)) });
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            rustix::process::ioctl_tiocsctty(std::os::fd::BorrowedFd::borrow_raw(0))?;
            Ok(())
        });
    }
    let deadline = std::time::Instant::now() + TERMINAL_SUPERVISOR_TIMEOUT;
    let child = command.spawn().unwrap();
    let mut cleanup = TerminalProcessGroups::new(&root, child.id());
    let mut terminal = unsafe { File::from_raw_fd(master) };
    wait_for_file_until(&root.join("stop-verified"), deadline);
    terminal.write_all(TERMINAL_PASSPHRASE).unwrap();
    let status = wait_child_until(child, deadline);
    assert!(status.success(), "PTY child failed: {status}\n{}", pty_output(&terminal));
    cleanup.disarm();
}

#[test]
fn background_tty_group_does_not_claim_the_foreground() {
    if isolated_ssh_test("ssh_transport::background_tty_group_does_not_claim_the_foreground") {
        return;
    }
    if let Some(root) = std::env::var_os("GITVANE_TEST_BACKGROUND_TTY_CHILD") {
        let root = PathBuf::from(root);
        let _environment = Environment::new(&root);
        let repo = repository(&root);
        let invoked = root.join("invoked");
        let ssh = script(
            &root.join("background-ssh"),
            &format!("#!/bin/sh\nprintf invoked > '{}'\nexit 1\n", invoked.display()),
        );
        unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
        unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
        let mut helper_command = Command::new("cat");
        helper_command.stdin(Stdio::piped()).stdout(Stdio::null());
        unsafe {
            helper_command.pre_exec(|| {
                if libc::setpgid(0, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut helper = helper_command.spawn().unwrap();
        publish(&root.join("helper-group"), helper.id().to_string().as_bytes());
        let terminal = File::open("/dev/tty").unwrap();
        let own_group = unsafe { libc::getpgrp() };
        unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
        assert_eq!(
            unsafe {
                libc::tcsetpgrp(std::os::fd::AsRawFd::as_raw_fd(&terminal), helper.id() as i32)
            },
            0
        );
        assert!(
            fetch_remote(
                repo.workdir().unwrap().to_str().unwrap(),
                &request(),
                &InteractiveCredential,
                git_engine::GitEnvironmentPolicy::ScrubInherited
            )
            .is_err()
        );
        assert!(invoked.exists());
        assert_eq!(
            unsafe { libc::tcsetpgrp(std::os::fd::AsRawFd::as_raw_fd(&terminal), own_group) },
            0
        );
        helper.kill().unwrap();
        wait_child(helper);
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let child_root = temp.path().join("child");
    std::fs::create_dir(&child_root).unwrap();
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    close_terminal_on_exec(master);
    close_terminal_on_exec(slave);
    let output = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    let error = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    assert!(output >= 0 && error >= 0);
    let mut child_command = Command::new(std::env::current_exe().unwrap());
    child_command
        .arg("--exact")
        .arg("ssh_transport::background_tty_group_does_not_claim_the_foreground")
        .arg("--nocapture")
        .env("GITVANE_TEST_BACKGROUND_TTY_CHILD", &child_root)
        .stdin(unsafe { Stdio::from(File::from_raw_fd(slave)) })
        .stdout(unsafe { Stdio::from(File::from_raw_fd(output)) })
        .stderr(unsafe { Stdio::from(File::from_raw_fd(error)) });
    unsafe {
        child_command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            rustix::process::ioctl_tiocsctty(std::os::fd::BorrowedFd::borrow_raw(0))?;
            Ok(())
        });
    }
    let deadline = std::time::Instant::now() + TERMINAL_SUPERVISOR_TIMEOUT;
    let child = child_command.spawn().unwrap();
    let mut cleanup = TerminalProcessGroups::new(&child_root, child.id());
    let terminal = unsafe { File::from_raw_fd(master) };
    let status = wait_child_until(child, deadline);
    assert!(status.success(), "PTY child failed: {status}\n{}", pty_output(&terminal));
    cleanup.disarm();
}

const JOB_CONTROL_STAGE: &str = "GITVANE_TEST_JOB_CONTROL_STAGE";
const JOB_CONTROL_ROOT: &str = "GITVANE_TEST_JOB_CONTROL_ROOT";
const JOB_CONTROL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const JOB_CONTROL_FIFO_PERMISSIONS: libc::mode_t = 0o600;
const JOB_CONTROL_SSH_RELEASE: &str = "ssh-release";
const JOB_CONTROL_SHELL_FOREGROUND: &str = "shell-foreground";
const JOB_CONTROL_DISPATCHED: &str = "ssh-dispatched";
const JOB_CONTROL_RESUMING: &str = "worker-resuming";
const JOB_CONTROL_RESUMED: &str = "worker-resumed";
const JOB_CONTROL_SSH_RELEASED: &str = "ssh-released";

const JOB_CONTROL_READY: &[u8] = b"ready\n";

fn job_control_events(root: &Path, names: &[&str]) -> Vec<File> {
    names
        .iter()
        .map(|name| {
            let path = root.join(name);
            let fifo = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), JOB_CONTROL_FIFO_PERMISSIONS) }, 0);
            std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap()
        })
        .collect()
}

fn notify_job_control(path: &Path) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .write_all(JOB_CONTROL_READY)
        .unwrap();
}

fn wait_for_job_control(path: &Path) {
    wait_for_job_control_until(path, std::time::Instant::now() + JOB_CONTROL_TIMEOUT);
}

fn wait_for_job_control_until(path: &Path, deadline: std::time::Instant) {
    let mut event = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    let mut descriptor = libc::pollfd { fd: event.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let timeout = i32::try_from(remaining.as_millis()).unwrap();
        let result = unsafe { libc::poll(&mut descriptor, 1, timeout) };
        if result == -1 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
        {
            assert!(std::time::Instant::now() < deadline, "missing {}", path.display());
            continue;
        }
        assert_eq!(result, 1, "missing {}", path.display());
        break;
    }
    assert_eq!(descriptor.revents, libc::POLLIN);
    let mut ready = [0; JOB_CONTROL_READY.len()];
    std::io::Read::read_exact(&mut event, &mut ready).unwrap();
    assert_eq!(ready, JOB_CONTROL_READY);
}

fn pty_output(terminal: &File) -> String {
    let descriptor = terminal.as_raw_fd();
    let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(unsafe { libc::fcntl(descriptor, libc::F_SETFL, flags | libc::O_NONBLOCK) }, 0);
    let mut output = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = unsafe { libc::read(descriptor, buffer.as_mut_ptr().cast(), buffer.len()) };
        if read <= 0 {
            return String::from_utf8_lossy(&output).into_owned();
        }
        output.extend_from_slice(&buffer[..read as usize]);
    }
}

fn wait_for_stop(pid: i32) {
    wait_stopped(pid, libc::SIGTSTP, true);
}

fn job_control_worker(root: &Path, background_prompt: bool) {
    if !background_prompt {
        wait_for_job_control(&root.join(JOB_CONTROL_SHELL_FOREGROUND));
    }
    let _environment = Environment::new(root);
    let repo = repository(root);
    let ready = root.join("ssh-ready");
    let body = if background_prompt {
        format!(
            "#!/bin/sh\nprintf 'ready\\n' > '{}'\nprintf 'Passphrase: ' > /dev/tty\nread answer < /dev/tty\n[ \"$answer\" = fixture-passphrase ] || exit 2\nexit 1\n",
            ready.display()
        )
    } else {
        format!(
            "#!/bin/sh\nprintf 'ready\\n' > '{}'\nread release < '{}' || exit 3\n[ \"$release\" = ready ] || exit 3\nprintf 'ready\\n' > '{}'\nexit 1\n",
            ready.display(),
            root.join(JOB_CONTROL_SSH_RELEASE).display(),
            root.join(JOB_CONTROL_SSH_RELEASED).display()
        )
    };
    let ssh = script(&root.join("job-control-ssh"), &body);
    unsafe { std::env::set_var("GIT_SSH_COMMAND", ssh) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
    let terminal = File::open("/dev/tty").unwrap();
    let worker_group = unsafe { libc::getpgrp() };
    let dispatched = std::cell::Cell::new(false);
    let resumed = std::cell::Cell::new(false);
    let result = fetch_remote_with_checkpoint(
        repo.workdir().unwrap().to_str().unwrap(),
        &request(),
        &InteractiveCredential,
        &|_| {
            if unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) } != worker_group {
                if !dispatched.replace(true) {
                    notify_job_control(&root.join(JOB_CONTROL_DISPATCHED));
                }
                if root.join(JOB_CONTROL_RESUMING).exists() && !resumed.replace(true) {
                    notify_job_control(&root.join(JOB_CONTROL_RESUMED));
                }
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::Transport { cause: TransportCause::Protocol, .. })));
}

fn job_control_shell(root: &Path, name: &str, background_prompt: bool) {
    let terminal = File::open("/dev/tty").unwrap();
    let shell_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut worker = Command::new(std::env::current_exe().unwrap());
    worker
        .arg("--exact")
        .arg(name)
        .arg("--nocapture")
        .env(JOB_CONTROL_STAGE, "worker")
        .env(JOB_CONTROL_ROOT, root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .process_group(0);
    let worker = worker.spawn().unwrap();
    let worker_group = worker.id() as i32;
    publish(&root.join("worker-group"), worker_group.to_string().as_bytes());
    if !background_prompt {
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), worker_group) }, 0);
        notify_job_control(&root.join(JOB_CONTROL_SHELL_FOREGROUND));
    }
    wait_for_job_control(&root.join("ssh-ready"));
    if background_prompt {
        wait_for_stop(worker_group);
        assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, shell_group);
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), worker_group) }, 0);
        assert_eq!(unsafe { libc::kill(-worker_group, libc::SIGCONT) }, 0);
        notify_job_control(&root.join("send-passphrase"));
    } else {
        wait_for_job_control(&root.join(JOB_CONTROL_DISPATCHED));
        let ssh_group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
        assert!(ssh_group > 0);
        assert_ne!(ssh_group, worker_group);
        publish(&root.join("ssh-group"), ssh_group.to_string().as_bytes());
        assert_eq!(unsafe { libc::kill(-ssh_group, libc::SIGTSTP) }, 0);
        wait_for_stop(worker_group);
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), shell_group) }, 0);
        assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, shell_group);
        assert_eq!(unsafe { libc::kill(-worker_group, libc::SIGCONT) }, 0);
        wait_for_stop(worker_group);
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), shell_group) }, 0);
        assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, shell_group);
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), worker_group) }, 0);
        publish(&root.join(JOB_CONTROL_RESUMING), b"ready");
        assert_eq!(unsafe { libc::kill(-worker_group, libc::SIGCONT) }, 0);
        wait_for_job_control(&root.join(JOB_CONTROL_RESUMED));
        assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, ssh_group);
        notify_job_control(&root.join(JOB_CONTROL_SSH_RELEASE));
        wait_for_job_control(&root.join(JOB_CONTROL_SSH_RELEASED));
    }
    let (waited, status) = wait_for_worker_exit(worker);
    assert_eq!(waited, worker_group);
    assert!(libc::WIFEXITED(status), "PTY worker stopped or was killed: {status}");
    assert_eq!(libc::WEXITSTATUS(status), 0, "PTY worker failed");
    assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, worker_group);
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), shell_group) }, 0);
}

fn wait_for_worker_exit(worker: std::process::Child) -> (i32, i32) {
    let (completed, completion) = mpsc::sync_channel(1);
    let waiter = std::thread::spawn(move || {
        let worker_id = i32::try_from(worker.id()).unwrap();
        let mut status = 0;
        loop {
            let result = unsafe { libc::waitpid(worker_id, &mut status, libc::WUNTRACED) };
            if result == -1
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            completed.send((result, status)).unwrap();
            break;
        }
    });
    let exit = completion.recv_timeout(JOB_CONTROL_TIMEOUT).unwrap();
    waiter.join().unwrap();
    exit
}

fn job_control_pty(name: &str, background_prompt: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("child");
    std::fs::create_dir(&root).unwrap();
    let events = [
        JOB_CONTROL_SSH_RELEASE,
        JOB_CONTROL_SHELL_FOREGROUND,
        JOB_CONTROL_DISPATCHED,
        JOB_CONTROL_RESUMED,
        JOB_CONTROL_SSH_RELEASED,
        "ssh-ready",
        "send-passphrase",
    ];
    let _event_guards = job_control_events(&root, &events);
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    close_terminal_on_exec(master);
    close_terminal_on_exec(slave);
    let output = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    let error = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    assert!(output >= 0 && error >= 0);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--exact")
        .arg(name)
        .arg("--nocapture")
        .env(JOB_CONTROL_STAGE, "shell")
        .env(JOB_CONTROL_ROOT, &root)
        .stdin(unsafe { Stdio::from(File::from_raw_fd(slave)) })
        .stdout(unsafe { Stdio::from(File::from_raw_fd(output)) })
        .stderr(unsafe { Stdio::from(File::from_raw_fd(error)) });
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            rustix::process::ioctl_tiocsctty(std::os::fd::BorrowedFd::borrow_raw(0))?;
            Ok(())
        });
    }
    let deadline = std::time::Instant::now() + TERMINAL_SUPERVISOR_TIMEOUT;
    let shell = command.spawn().unwrap();
    let mut cleanup = TerminalProcessGroups::new(&root, shell.id());
    let mut terminal = unsafe { File::from_raw_fd(master) };
    if background_prompt {
        wait_for_job_control_until(&root.join("send-passphrase"), deadline);
        terminal.write_all(TERMINAL_PASSPHRASE).unwrap();
    }
    let status = wait_child_until(shell, deadline);
    assert!(status.success(), "PTY shell failed: {status}\n{}", pty_output(&terminal));
    cleanup.disarm();
}

fn job_control_case(name: &str, background_prompt: bool) {
    match std::env::var(JOB_CONTROL_STAGE).as_deref() {
        Ok("worker") => {
            let root = PathBuf::from(std::env::var(JOB_CONTROL_ROOT).unwrap());
            job_control_worker(&root, background_prompt);
        }
        Ok("shell") => {
            let root = PathBuf::from(std::env::var(JOB_CONTROL_ROOT).unwrap());
            job_control_shell(&root, name, background_prompt);
        }
        _ => job_control_pty(name, background_prompt),
    }
}

#[test]
fn suspended_ssh_resumed_in_background_keeps_the_shell_foreground() {
    if isolated_ssh_test(
        "ssh_transport::suspended_ssh_resumed_in_background_keeps_the_shell_foreground",
    ) {
        return;
    }
    job_control_case(
        "ssh_transport::suspended_ssh_resumed_in_background_keeps_the_shell_foreground",
        false,
    );
}

#[test]
fn background_passphrase_prompt_stops_until_foregrounded() {
    if isolated_ssh_test("ssh_transport::background_passphrase_prompt_stops_until_foregrounded") {
        return;
    }
    job_control_case("ssh_transport::background_passphrase_prompt_stops_until_foregrounded", true);
}

#[test]
fn core_ssh_command_keeps_its_arguments() {
    if isolated_ssh_test("ssh_transport::core_ssh_command_keeps_its_arguments") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let log = temp.path().join("arguments");
    let command = script(
        &temp.path().join("argument ssh"),
        &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexit 1\n", log.display()),
    );
    repo.config()
        .unwrap()
        .set_str("core.sshCommand", &format!("'{}' -i 'key file'", command.display()))
        .unwrap();
    assert!(fetch(&repo).is_err());
    let arguments = std::fs::read_to_string(&log).unwrap();
    assert!(arguments.starts_with("-i\nkey file\n"), "{arguments}");
}

#[test]
fn ssh_push_runs_the_user_hook_once_with_the_update_and_stops_on_failure() {
    if isolated_ssh_test(
        "ssh_transport::ssh_push_runs_the_user_hook_once_with_the_update_and_stops_on_failure",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-hook-input");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let new = advance_local(&fixture);
    let hook_input = temp.path().join("hook-input");
    install_pre_push_hook(
        &fixture.local,
        &format!("#!/bin/sh\ncat >> '{}'\nexit 1\n", hook_input.display()),
    );
    let refused = push_branch_with_checkpoint(
        fixture_path(&fixture),
        &PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            force: false,
        },
        &NoCredential,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(refused.is_err());
    assert_eq!(
        std::fs::read_to_string(hook_input).unwrap(),
        format!("{MAIN_REF} {new} {MAIN_REF} {old}\n")
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

const DESCRIPTOR_DIRECTORY: &str = "/dev/fd";
const REPEATED_FETCHES: usize = 4;
const UNSTARTABLE_PROGRAM: &str = "#!/nonexistent/interpreter\n";
const EXECUTABLE_MODE: u32 = 0o755;

fn open_descriptors() -> usize {
    std::fs::read_dir(DESCRIPTOR_DIRECTORY).unwrap().count()
}

fn zombie_children() -> usize {
    let output = Command::new("ps").args(["-A", "-o", "ppid=,stat="]).output().unwrap();
    assert!(output.status.success());
    let parent = std::process::id().to_string();
    let listing = String::from_utf8(output.stdout).unwrap();
    assert!(listing.lines().any(|line| line.split_whitespace().next() == Some(parent.as_str())));
    listing
        .lines()
        .filter_map(|line| line.trim().split_once(char::is_whitespace))
        .filter(|(ppid, state)| *ppid == parent && state.trim_start().starts_with('Z'))
        .count()
}

#[test]
fn repeated_ssh_fetches_leave_the_open_descriptor_count_unchanged() {
    if isolated_ssh_test(
        "ssh_transport::repeated_ssh_fetches_leave_the_open_descriptor_count_unchanged",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let _environment = Environment::new(root.path());
    let fixture = BareRemoteFixture::new("ssh-descriptors");
    local_transport(&fixture);
    fetch(&fixture.local).unwrap();
    let settled = open_descriptors();

    for _ in 0..REPEATED_FETCHES {
        fetch(&fixture.local).unwrap();
    }

    assert_eq!(open_descriptors(), settled);
}

#[test]
fn an_ssh_program_that_cannot_start_is_reported_and_leaves_no_zombie() {
    if isolated_ssh_test(
        "ssh_transport::an_ssh_program_that_cannot_start_is_reported_and_leaves_no_zombie",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let _environment = Environment::new(root.path());
    let repo = repository(root.path());
    let program = root.path().join("unstartable-ssh");
    std::fs::write(&program, UNSTARTABLE_PROGRAM).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    unsafe { std::env::set_var("GIT_SSH", &program) };
    fetch(&repo).unwrap_err();
    let settled = open_descriptors();

    fetch(&repo).unwrap_err();

    assert_eq!(zombie_children(), 0);
    assert_eq!(open_descriptors(), settled);
}

#[test]
fn ssh_url_paths_reach_the_server_as_git_sends_them() {
    if isolated_ssh_test("ssh_transport::ssh_url_paths_reach_the_server_as_git_sends_them") {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let _environment = Environment::new(root.path());
    let repo = repository(root.path());
    let log = root.path().join("ssh-arguments");
    let command = script(
        &root.path().join("ssh-record"),
        &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\nexit 1\n", log.display()),
    );
    unsafe { std::env::set_var("GIT_SSH_COMMAND", &command) };

    for (url, path) in [
        ("ssh://git@example.test/~/repository.git", "~/repository.git"),
        ("ssh://git@example.test/~owner/repository.git", "~owner/repository.git"),
        ("ssh://git@example.test/srv/a%20b.git", "/srv/a b.git"),
        ("ssh://git@example.test/srv/a?b#c.git", "/srv/a?b#c.git"),
        ("git@example.test:/~/repository.git", "~/repository.git"),
        ("git@example.test:a%20b.git", "a%20b.git"),
    ] {
        repo.remote_set_url("origin", url).unwrap();

        fetch(&repo).unwrap_err();

        let sent = std::fs::read_to_string(&log).unwrap();
        assert!(sent.trim_end().ends_with(&format!("git-upload-pack '{path}'")), "{url}: {sent}");
        std::fs::remove_file(&log).unwrap();
    }

    for url in ["ssh://git@example.test/srv/a%00b.git", "ssh://git@example.test/srv/a%0Ab.git"] {
        repo.remote_set_url("origin", url).unwrap();

        fetch(&repo).unwrap_err();

        assert!(!log.exists(), "{url}");
    }
}

#[test]
fn an_ssh_clone_uses_the_ssh_program_and_keeps_the_typed_url_as_origin() {
    if isolated_ssh_test(
        "ssh_transport::an_ssh_clone_uses_the_ssh_program_and_keeps_the_typed_url_as_origin",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let _environment = Environment::new(root.path());
    std::fs::write(
        root.path().join("home/.gitconfig"),
        "[url \"ssh://git@example.test/\"]\n\tinsteadOf = https://alias.example.test/\n",
    )
    .unwrap();
    let fixture = BareRemoteFixture::new("ssh-clone");
    local_transport(&fixture);
    fixture.remote.set_head(MAIN_REF).unwrap();
    let typed = "https://alias.example.test/repository.git";
    let destination = root.path().join("cloned");
    let process = CloneProcess::new(
        CloneUrl::try_from(typed.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    );

    let completion = process.run(|_| {}).unwrap();

    assert!(matches!(completion, CloneCompletion::Succeeded { head_oid: Some(_), .. }));
    let cloned = git2::Repository::open(&destination).unwrap();
    let origin = cloned.config().unwrap().get_string("remote.origin.url").unwrap();
    assert_eq!(origin, typed);
}
