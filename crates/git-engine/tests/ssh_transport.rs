#![cfg(unix)]

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use git_engine::{fetch_remote, CredentialRequest, CredentialSource, GitCredential};
use shared_errors::Error;
use shared_types::FetchRequest;

const REMOTE_URL: &str = "git@example.test:repository.git";
const ENV_KEYS: [&str; 9] = [
    "PATH",
    "HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "SSH_ASKPASS",
    "GIT_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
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
            "#!/bin/sh\nif [ \"$1\" = -F ]; then printf 'identityfile /default-key\\n'; exit 0; fi\nif [ \"$1\" = -G ]; then printf 'identityfile /default-key\\nidentityfile {}\\n'; exit 0; fi\nprintf invoked >> '{}'\nexit 1\n",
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
            "#!/bin/sh\nif [ \"$1\" = -F ]; then printf 'identityfile /default-key\\n'; exit 0; fi\nif [ \"$1\" = -G ]; then printf 'identityfile /default-key\\nidentityfile {}\\n'; exit 0; fi\nprintf invoked >> '{}'\nexit 1\n",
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
    assert!(std::fs::read_to_string(&environment_log).unwrap().len() >= 1);
    assert!(!config_log.exists());
    assert!(!git_ssh_log.exists());
    std::env::remove_var("GIT_SSH_COMMAND");
    assert!(fetch(&repo).is_err());
    assert!(std::fs::read_to_string(&config_log).unwrap().len() >= 1);
    assert!(!git_ssh_log.exists());
}

#[test]
fn encrypted_key_can_be_unlocked_through_git_or_ssh_askpass() {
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
    let after_git = std::fs::read_to_string(&log).unwrap().len();
    assert!(after_git >= 1);
    std::env::remove_var("GIT_ASKPASS");
    std::env::set_var("SSH_ASKPASS", askpass);
    assert!(fetch(&repo).is_err());
    assert!(std::fs::read_to_string(log).unwrap().len() > after_git);
}
