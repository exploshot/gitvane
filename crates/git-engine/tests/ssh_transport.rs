#![cfg(unix)]

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use git_engine::{fetch_remote, CredentialRequest, CredentialSource, GitCredential};
use shared_errors::Error;
use shared_types::{FetchRequest, PullPolicy, PullRequest, PullStatus};

mod common;

use common::bare_remote::{
    BareRemoteFixture, FETCH_REFSPEC, LOCAL_CONTENT, LOCAL_MESSAGE, MAIN_REF, TRACKED_FILE,
    TRACKING_REF,
};
use common::{commit_all, write_file};
use git_engine::{
    delete_remote_branch_with_checkpoint, fetch_remote_with_checkpoint,
    push_branch_with_checkpoint, DeleteRemoteBranchRequest, PushRequest, TransportCheckpointPhase,
};

const REMOTE_URL: &str = "git@example.test:repository.git";
const ENV_KEYS: [&str; 18] = [
    "PATH",
    "HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "SSH_ASKPASS",
    "GIT_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
    "GIT_SSH_VARIANT",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GITVANE_GIT_SERVER_TIMEOUT_MS",
];
static ENV_LOCK: Mutex<()> = Mutex::new(());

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
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        std::env::set_var("HOME", home);
        std::env::set_var("GIT_CONFIG_GLOBAL", global);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::remove_var("GIT_SSH_COMMAND");
        std::env::remove_var("GIT_SSH");
        std::env::remove_var("SSH_ASKPASS");
        std::env::remove_var("GIT_ASKPASS");
        std::env::remove_var("SSH_ASKPASS_REQUIRE");
        for key in &ENV_KEYS[9..] {
            std::env::remove_var(key);
        }
        Self { _lock: lock, previous }
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        for (key, value) in &self.previous {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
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
    )
}

fn script(path: &Path, body: &str) -> PathBuf {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path.to_path_buf()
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
    std::env::set_var("GIT_SSH_COMMAND", &command);
    std::env::set_var("GIT_SSH_VARIANT", "ssh");
    fixture.local.remote_set_url("origin", REMOTE_URL).unwrap();
    command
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
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-fetch-success");
    local_transport(&fixture);
    let old = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let new = fixture.advance_remote();
    let phases = Mutex::new(Vec::new());
    let refused =
        fetch_remote_with_checkpoint(fixture_path(&fixture), &request(), &NoCredential, &|phase| {
            phases.lock().unwrap().push(phase);
            assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), old);
            if phase == TransportCheckpointPhase::FetchBeforeTipUpdate {
                Err(Error::Validation { reason: "checkpoint refused".to_owned() })
            } else {
                Ok(())
            }
        });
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
fn ssh_push_and_delete_succeed_with_repository_environment_removed() {
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let fixture = BareRemoteFixture::new("ssh-push-delete-success");
    local_transport(&fixture);
    let old = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let new = advance_local(&fixture);
    std::env::set_var("GIT_DIR", temp.path().join("other.git"));
    std::env::set_var("GIT_WORK_TREE", temp.path().join("wrong-tree"));
    std::env::set_var("GIT_INDEX_FILE", temp.path().join("wrong-index"));
    std::env::set_var("GIT_OBJECT_DIRECTORY", temp.path().join("wrong-objects"));
    std::env::set_var("GIT_ALTERNATE_OBJECT_DIRECTORIES", temp.path().join("wrong-alternates"));
    std::env::set_var("GIT_COMMON_DIR", temp.path().join("wrong-common"));
    std::env::set_var("GIT_NAMESPACE", "wrong-namespace");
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
    )
    .unwrap();
    assert_eq!(push.local_oid, new.to_string());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
    let observed_push = push_phases.lock().unwrap();
    assert!(!observed_push.is_empty());
    assert!(observed_push.contains(&TransportCheckpointPhase::PushBeforeUpload));
    drop(observed_push);
    let delete_phases = Mutex::new(Vec::new());
    let deletion = delete_remote_branch_with_checkpoint(
        fixture_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            expected_remote_oid: new.to_string(),
        },
        &NoCredential,
        &|phase| {
            delete_phases.lock().unwrap().push(phase);
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), new);
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(deletion.deleted_remote_oid, new.to_string());
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
    let observed_delete = delete_phases.lock().unwrap();
    assert!(!observed_delete.is_empty());
    assert!(observed_delete.contains(&TransportCheckpointPhase::PushBeforeUpload));
}

#[test]
fn ssh_push_reports_remote_hook_rejection() {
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
    );
    assert!(matches!(result, Err(Error::PushRejected { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn ssh_push_checkpoint_runs_before_the_user_pre_push_hook() {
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
    let refused =
        push_branch_with_checkpoint(fixture_path(&fixture), &request, &NoCredential, &|phase| {
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                return Err(Error::Validation { reason: "checkpoint refused".to_owned() });
            }
            Ok(())
        });
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert!(!invoked.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
    assert!(push_branch_with_checkpoint(fixture_path(&fixture), &request, &NoCredential, &|_| Ok(
        ()
    ))
    .is_err());
    assert!(invoked.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), old);
}

#[test]
fn ssh_push_reports_non_fast_forward_after_advertisement_race() {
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
    std::env::set_var("GIT_SSH_COMMAND", script_path);
    std::env::set_var("GIT_SSH_VARIANT", "ssh");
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
    );
    assert!(matches!(result, Err(Error::PushNonFastForward { .. })));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), competing);
}

#[test]
fn match_user_port_and_identity_tokens_are_checked_before_transfer() {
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
            "#!/bin/sh\ncase \"$*\" in *'-F /dev/null'*) printf 'hostname example.test\\nuser git\\nport 2222\\nidentityfile /default-key\\n'; exit 0 ;; *'-l git -p 2222 -G example.test'*) printf 'hostname example.test\\nuser git\\nport 2222\\nidentityfile ~/.ssh/%r@%h\\n'; exit 0 ;; *'-G'*) printf 'hostname example.test\\nuser wrong\\nport 22\\nidentityfile /default-key\\n'; exit 0 ;; esac\nprintf invoked >> '{}'\nexit 1\n",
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
    let temp = tempfile::tempdir().unwrap();
    let _environment = Environment::new(temp.path());
    let repo = repository(temp.path());
    let invoked = temp.path().join("invoked");
    let ssh = script(
        &temp.path().join("stall-ssh"),
        &format!("#!/bin/sh\nprintf '%s' \"$$\" > '{}'\nsleep 10\n", invoked.display()),
    );
    std::env::set_var("GIT_SSH_COMMAND", ssh);
    std::env::set_var("GIT_SSH_VARIANT", "ssh");
    std::env::set_var("GITVANE_GIT_SERVER_TIMEOUT_MS", "200");
    let start = std::time::Instant::now();
    let error = fetch(&repo).unwrap_err();
    assert!(matches!(error, Error::RemoteTransport { .. }));
    assert!(invoked.exists());
    assert!(start.elapsed().as_secs() < 3);
    let pid: i32 = std::fs::read_to_string(invoked).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
}

#[test]
fn ssh_pull_cancellation_stops_an_active_transfer() {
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
    std::env::set_var("GIT_SSH_COMMAND", ssh);
    std::env::set_var("GIT_SSH_VARIANT", "ssh");
    let start = std::time::Instant::now();
    let outcome = git_engine::pull_branch(
        fixture_path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &NoCredential,
        &|| invoked.exists(),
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
fn missing_configured_identity_is_a_typed_refusal_without_fallback() {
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
    assert!(matches!(fetch(&repo), Err(Error::RemoteTransport { .. })));
    assert!(!invoked.exists());
}

#[test]
fn git_ssh_command_precedes_core_ssh_command() {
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
    std::env::set_var("GIT_SSH_COMMAND", &environment_command);
    std::env::set_var("GIT_SSH", git_ssh_command);
    assert!(fetch(&repo).is_err());
    assert!(!std::fs::read_to_string(&environment_log).unwrap().is_empty());
    assert!(!config_log.exists());
    assert!(!git_ssh_log.exists());
    std::env::remove_var("GIT_SSH_COMMAND");
    assert!(fetch(&repo).is_err());
    assert!(!std::fs::read_to_string(&config_log).unwrap().is_empty());
    assert!(!git_ssh_log.exists());
}

#[test]
fn encrypted_key_uses_ssh_askpass_without_copying_git_askpass() {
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
            "#!/bin/sh\npass=$(\"$SSH_ASKPASS\" 'Key passphrase')\nif ssh-keygen -y -P \"$pass\" -f '{}' >/dev/null 2>&1; then printf unlocked >> '{}'; fi\nexit 1\n",
            key.display(),
            log.display(),
        ),
    );
    std::env::set_var("GIT_SSH_COMMAND", ssh);
    std::env::set_var("GIT_ASKPASS", &askpass);
    assert!(fetch(&repo).is_err());
    assert!(!log.exists());
    std::env::remove_var("GIT_ASKPASS");
    std::env::set_var("SSH_ASKPASS", askpass);
    assert!(fetch(&repo).is_err());
    assert!(!std::fs::read_to_string(log).unwrap().is_empty());
}
