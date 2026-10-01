#![cfg(unix)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::common;
use git_engine::{
    AllowedCredentialKinds, CredentialRequest, GitCredential, RemoteIntent, RepositoryCredentials,
};
use ngg::ipc::dispatch::with_repository_credentials;
use providers::git_config_credentials::GitConfigCredentials;
use shared_errors::Error;
use syn::visit::Visit;

const REMOTE_URL: &str = "https://example.test/repository.git";
const REMOTE_HOST: &str = "example.test";
const HELPER_USER: &str = "fixture-user";
const SECRET: &str = "desktop-helper-secret-never-print";
const EXPIRY_ATTRIBUTE: &str = "password_expiry_utc=4102444800";
const ISOLATED_TEST: &str = concat!(
    "desktop_git_config_credentials::",
    "desktop_credentials_fill_approve_and_reject_through_repository_git_config"
);
const REFRESH_ATTRIBUTE: &str = "oauth_refresh_token=desktop-refresh-canary";
const HELPER_ATTRIBUTES_GIT_VERSION: (u32, u32) = (2, 41);
const SOURCE_ROOT: &str = "src";
const MAIN_SOURCE: &str = "src/main.rs";
const MANAGED_FACTORY: &str = "GitConfigCredentials";
const FACTORY_TRAIT: &str = "RepositoryCredentials";
const PER_OPERATION_SOURCE: &str = "CredentialSource";
const TAURI_STATE: &str = "State";
const EXPECTED_CREDENTIAL_COMMANDS: usize = 12;
const TEST_ENV_KEYS: [&str; 7] = [
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "HOME",
    "GIT_TERMINAL_PROMPT",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
];
static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestEnvironment {
    _lock: MutexGuard<'static, ()>,
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl TestEnvironment {
    fn new(directory: &Path) -> Self {
        let lock = TEST_ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = TEST_ENV_KEYS.iter().map(|key| (*key, std::env::var_os(key))).collect();
        let home = directory.join("home");
        std::fs::create_dir(&home).unwrap();
        let global = directory.join("global.gitconfig");
        let system = directory.join("system.gitconfig");
        std::fs::write(&global, "").unwrap();
        std::fs::write(&system, "").unwrap();
        unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", global) };
        unsafe { std::env::set_var("GIT_CONFIG_SYSTEM", system) };
        unsafe { std::env::set_var("GIT_CONFIG_NOSYSTEM", "1") };
        unsafe { std::env::set_var("HOME", home) };
        unsafe { std::env::set_var("GIT_TERMINAL_PROMPT", "0") };
        unsafe { std::env::remove_var("GIT_ASKPASS") };
        unsafe { std::env::remove_var("SSH_ASKPASS") };
        Self { _lock: lock, previous }
    }
}

impl Drop for TestEnvironment {
    fn drop(&mut self) {
        for (key, value) in &self.previous {
            match value {
                Some(value) => unsafe { std::env::set_var(*key, value) },
                None => unsafe { std::env::remove_var(*key) },
            }
        }
    }
}

fn request() -> CredentialRequest {
    CredentialRequest::for_remote_url(
        REMOTE_URL,
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: false,
            user_pass_plaintext: true,
        },
        RemoteIntent::Push,
    )
    .unwrap()
}

fn installed_git_version() -> (u32, u32) {
    let output = std::process::Command::new("git").arg("--version").output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let version = text.split_whitespace().nth(2).unwrap();
    let mut parts = version.split('.').map(|part| part.parse::<u32>().unwrap());
    (parts.next().unwrap(), parts.next().unwrap())
}

fn configure_repository_helper(directory: &Path) -> (PathBuf, PathBuf) {
    let repository = git2::Repository::init(directory.join("repository")).unwrap();
    let log = directory.join("helper-actions");
    let script = directory.join("credential-helper.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{log}'\nif [ \"$1\" = get ]; then printf 'username={HELPER_USER}\\npassword={SECRET}\\n{EXPIRY_ATTRIBUTE}\\n{REFRESH_ATTRIBUTE}\\n'; else cat > '{dir}/helper-'\"$1\"; fi\n",
            log = log.display(),
            dir = directory.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut config =
        std::fs::OpenOptions::new().append(true).open(repository.path().join("config")).unwrap();
    writeln!(config, "[credential]\n\thelper =\n\thelper = !{}", script.display()).unwrap();
    (repository.workdir().unwrap().to_path_buf(), log)
}

#[test]
fn desktop_credentials_fill_approve_and_reject_through_repository_git_config() {
    if common::delegated_to_isolated_process(ISOLATED_TEST) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let _environment = TestEnvironment::new(temp.path());
    let (repository, log) = configure_repository_helper(temp.path());
    let factory: Arc<dyn RepositoryCredentials> = Arc::new(GitConfigCredentials);
    with_repository_credentials(factory.as_ref(), &repository, |source| {
        let credential = source.credential(&request())?;
        assert!(matches!(
            credential,
            GitCredential::UserPassPlaintext { ref username, .. } if username == HELPER_USER
        ));
        source.authenticated();
        Ok(())
    })
    .unwrap();
    let refused = with_repository_credentials(factory.as_ref(), &repository, |source| {
        source.credential(&request())?;
        Err::<(), _>(Error::Authentication { host: REMOTE_HOST.to_owned(), username: None })
    })
    .unwrap_err();
    assert!(matches!(refused, Error::Authentication { .. }));
    let actions = std::fs::read_to_string(&log).unwrap();
    let actions = actions.lines().collect::<Vec<_>>();
    assert_eq!(actions, ["get", "store", "get", "erase"], "expected vs actual helper actions");
    let attributes_supported = installed_git_version() >= HELPER_ATTRIBUTES_GIT_VERSION;
    let settled = ["store", "erase"].map(|action| {
        std::fs::read_to_string(temp.path().join(format!("helper-{action}"))).unwrap()
    });
    for data in settled {
        assert!(data.contains(&format!("host={REMOTE_HOST}")));
        assert!(data.contains(&format!("username={HELPER_USER}")));
        assert_eq!(data.contains(EXPIRY_ATTRIBUTE), attributes_supported);
        assert_eq!(data.contains(REFRESH_ATTRIBUTE), attributes_supported);
    }
    assert!(!std::fs::read_to_string(&log).unwrap().contains(SECRET));

    let second = temp.path().join("second");
    std::fs::create_dir(&second).unwrap();
    let (other_repository, other_log) = configure_repository_helper(&second);
    with_repository_credentials(factory.as_ref(), &other_repository, |source| {
        source.credential(&request())?;
        source.authenticated();
        Ok(())
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(other_log).unwrap().lines().collect::<Vec<_>>(),
        ["get", "store"]
    );
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 4);
}

#[derive(Default)]
struct Identifiers(Vec<String>);

impl<'ast> Visit<'ast> for Identifiers {
    fn visit_path_segment(&mut self, segment: &'ast syn::PathSegment) {
        self.0.push(segment.ident.to_string());
        syn::visit::visit_path_segment(self, segment);
    }
}

#[derive(Default)]
struct ManagedStates(Vec<Vec<String>>);

impl<'ast> Visit<'ast> for ManagedStates {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "manage" {
            let mut found = Identifiers::default();
            for argument in &call.args {
                found.visit_expr(argument);
            }
            self.0.push(found.0);
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

#[derive(Default)]
struct StateParameters {
    factory: usize,
    per_operation: Vec<String>,
}

impl<'ast> Visit<'ast> for StateParameters {
    fn visit_pat_type(&mut self, parameter: &'ast syn::PatType) {
        let mut found = Identifiers::default();
        found.visit_type(&parameter.ty);
        let names = found.0;
        if names.iter().any(|name| name == TAURI_STATE) {
            if names.iter().any(|name| name == FACTORY_TRAIT) {
                self.factory += 1;
            }
            if names.iter().any(|name| name == PER_OPERATION_SOURCE) {
                self.per_operation.push(names.join("::"));
            }
        }
        syn::visit::visit_pat_type(self, parameter);
    }
}

fn source_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            source_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn desktop_shell_manages_the_git_config_credential_factory_for_every_credential_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let main = syn::parse_file(&std::fs::read_to_string(root.join(MAIN_SOURCE)).unwrap()).unwrap();
    let mut managed = ManagedStates::default();
    managed.visit_file(&main);
    assert!(!managed.0.is_empty());
    let factories = managed
        .0
        .iter()
        .filter(|names| names.iter().any(|name| name == FACTORY_TRAIT))
        .collect::<Vec<_>>();
    assert_eq!(factories.len(), 1, "expected vs actual managed credential factories");
    assert!(factories[0].iter().any(|name| name == MANAGED_FACTORY));
    assert!(!managed.0.iter().flatten().any(|name| name == PER_OPERATION_SOURCE));
    let mut files = Vec::new();
    source_files(&root.join(SOURCE_ROOT), &mut files);
    assert!(files.len() > 1);
    let mut parameters = StateParameters::default();
    for file in &files {
        parameters.visit_file(&syn::parse_file(&std::fs::read_to_string(file).unwrap()).unwrap());
    }
    assert_eq!(
        parameters.factory, EXPECTED_CREDENTIAL_COMMANDS,
        "expected vs actual commands taking the credential factory"
    );
    assert!(parameters.per_operation.is_empty(), "{:?}", parameters.per_operation);
}
