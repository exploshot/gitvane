#![cfg(unix)]

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, FetchRequest, GitCredential,
    GitEnvironmentPolicy, RemoteIntent, RepositoryCredentials, fetch_remote,
};
use providers::git_config_credentials::{GitConfigCredentialSource, GitConfigCredentials};
use shared_errors::{AutomaticFetchRefusal, CredentialHelperFailure, Error};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

const REMOTE_URL: &str = "https://example.test/repository.git";
const FIRST_REMOTE_URL: &str = "https://example.test/repository-a.git";
const SECOND_REMOTE_URL: &str = "https://example.test/repository-b.git";
const EXPECTED_CREDENTIAL_HELPER_ACTIONS: usize = 2;
const SECRET: &str = "helper-secret-never-print";
const HELPER_START_HANG_GUARD: Duration = Duration::from_secs(15);
const HELPER_CANCEL_HANG_GUARD: Duration = Duration::from_secs(10);
const SSH_URL_WITHOUT_USER: &str = "ssh://git.corp.test/repository.git";
const ISOLATED_TEST_PROCESS: &str = "GV_CREDENTIAL_ISOLATED_TEST";
const NULL_GIT_CONFIG: &str = "/dev/null";

pub(crate) fn isolated_test(directory: &Path) -> bool {
    let name = test_support::this_test();
    if std::env::var(ISOLATED_TEST_PROCESS).as_deref() == Ok(name.as_str()) {
        return true;
    }
    let home = directory.join("home");
    std::fs::create_dir(&home).unwrap();
    let output = test_support::test_process(&name)
        .arg("--nocapture")
        .env(ISOLATED_TEST_PROCESS, &name)
        .env("GIT_CONFIG_GLOBAL", NULL_GIT_CONFIG)
        .env("GIT_CONFIG_SYSTEM", NULL_GIT_CONFIG)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("HOME", home)
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .output()
        .unwrap();
    test_support::assert_one_test_ran(&output);
    false
}

macro_rules! isolated_environment {
    ($directory:expr) => {
        if !isolated_test($directory) {
            return;
        }
    };
}

fn request() -> CredentialRequest {
    request_for(REMOTE_URL)
}

pub(crate) fn request_for(url: &str) -> CredentialRequest {
    CredentialRequest::for_remote_url(
        url,
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: false,
            user_pass_plaintext: true,
        },
        RemoteIntent::Fetch,
    )
    .unwrap()
}

#[test]
fn approval_is_bound_to_the_only_unsettled_remote() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    repository.config().unwrap().set_bool("credential.useHttpPath", true).unwrap();
    let approvals = temp.path().join("approvals");
    let actions = temp.path().join("actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\ninput=$(cat)\nprintf '%s\\n' \"$1\" >> '{}'\nif [ \"$1\" = get ]; then case \"$input\" in *repository-a.git*) printf 'protocol=https\\nhost=example.test\\nusername=first-user\\npassword=first-secret\\n' ;; *) printf 'protocol=https\\nhost=example.test\\nusername=second-user\\npassword=second-secret\\n' ;; esac; fi\nif [ \"$1\" = store ]; then printf '%s\\n' \"$input\" >> '{}'; fi\n",
            actions.display(),
            approvals.display(),
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let first = source.credential(&request_for(FIRST_REMOTE_URL)).unwrap();
    assert!(
        matches!(first, GitCredential::UserPassPlaintext { username, .. } if username == "first-user")
    );
    assert!(source.credential(&request_for(SECOND_REMOTE_URL)).is_err());
    let ssh_request = CredentialRequest::for_remote_url(
        SSH_URL_WITHOUT_USER,
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: true,
            user_pass_plaintext: false,
        },
        RemoteIntent::Fetch,
    )
    .unwrap();
    assert!(matches!(
        source.credential(&ssh_request),
        Err(shared_errors::Error::Authentication { .. })
    ));
    source.authenticated();

    let helper_actions = std::fs::read_to_string(actions).unwrap();
    assert!(helper_actions.lines().count() >= EXPECTED_CREDENTIAL_HELPER_ACTIONS);
    assert_eq!(helper_actions.lines().collect::<Vec<_>>(), ["get", "store"]);
    let approval = std::fs::read_to_string(approvals).unwrap();
    let approved_users: Vec<_> =
        approval.lines().filter_map(|line| line.strip_prefix("username=")).collect();
    assert!(
        approved_users.len() >= helper_actions.lines().filter(|action| *action == "store").count()
    );
    assert_eq!(approved_users, ["first-user"]);
}

fn configure_helper(repository: &git2::Repository, script: &Path) {
    use std::io::Write;

    let mut config =
        std::fs::OpenOptions::new().append(true).open(repository.path().join("config")).unwrap();
    writeln!(config, "[credential]\n\thelper =\n\thelper = !{}", script.display()).unwrap();
}

fn helper_script(directory: &Path, body: &str) -> std::path::PathBuf {
    let script = directory.join("credential-helper.sh");
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    script
}

#[test]
fn configured_helper_fills_and_receives_approve_and_reject() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let log = temp.path().join("helper-actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n",
            log.display()
        ),
    );
    configure_helper(&repository, &script);
    let population = [true, false];
    for authenticated in population {
        let source = GitConfigCredentialSource::with_interaction(
            repository.workdir().unwrap().to_path_buf(),
            false,
        );
        let credential = source.credential(&request()).unwrap();
        assert!(
            matches!(credential, GitCredential::UserPassPlaintext { username, .. } if username == "fixture-user")
        );
        source.finish(authenticated).unwrap();
    }
    let actions = std::fs::read_to_string(log).unwrap();
    assert!(actions.lines().count() >= 1);
    assert_eq!(actions.lines().count(), population.len() * 2);
    assert_eq!(actions.lines().collect::<Vec<_>>(), ["get", "store", "get", "erase"]);
    assert!(!actions.contains(SECRET));
}

#[test]
fn helper_with_mismatched_host_is_refused_without_disclosing_secret() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'protocol=https\\nhost=other.test\\nusername=fixture-user\\npassword={SECRET}\\n'; fi\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let error = match source.credential(&request()) {
        Ok(_) => panic!("mismatched host credential was accepted"),
        Err(error) => error,
    };
    assert!(!error.to_string().contains(SECRET));
}

#[test]
fn noninteractive_missing_credential_returns_promptly_with_typed_error() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(temp.path(), "#!/bin/sh\nexit 0\n");
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let error = match source.credential(&request()) {
        Ok(_) => panic!("missing credential was accepted"),
        Err(error) => error,
    };
    assert!(matches!(&error, shared_errors::Error::MissingCredential { .. }));
    assert_eq!(error.code(), "missing_credential");
}

#[test]
fn cancelled_operation_terminates_noninteractive_fill() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let entered = temp.path().join("helper-entered");
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nprintf entered > '{}'\nsleep 30\n", entered.display()),
    );
    configure_helper(&repository, &script);
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let source = GitConfigCredentials
        .for_repository(repository.workdir().unwrap(), std::sync::Arc::clone(&cancelled));
    let (result_sender, result_receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        result_sender.send(source.credential(&request())).unwrap();
    });
    let deadline = Instant::now() + HELPER_START_HANG_GUARD;
    while !entered.exists() {
        assert!(Instant::now() < deadline, "credential helper did not start");
        std::thread::yield_now();
    }
    cancelled.store(true, std::sync::atomic::Ordering::Release);
    let result = result_receiver.recv_timeout(HELPER_CANCEL_HANG_GUARD).unwrap();
    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == "git credential operation was cancelled"
    ));
    worker.join().unwrap();
}

#[test]
fn two_connection_push_reuses_one_fill_and_approves_once() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let log = temp.path().join("actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n",
            log.display()
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let push_request = CredentialRequest::for_remote_url(
        REMOTE_URL,
        None,
        request().allowed(),
        RemoteIntent::Push,
    )
    .unwrap();
    assert!(matches!(
        source.credential(&push_request).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(matches!(
        source.credential(&push_request).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(matches!(
        source.credential(&push_request).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    let actions = std::fs::read_to_string(log).unwrap();
    let observed: Vec<_> = actions.lines().collect();
    assert!(!observed.is_empty());
    assert_eq!(observed, ["get", "store"]);
}

#[test]
fn helper_username_must_match_url_username() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nprintf 'username=other-user\\npassword={SECRET}\\n'\n"),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let request = CredentialRequest::for_remote_url(
        "https://expected-user@example.test/repository.git",
        Some("expected-user"),
        request().allowed(),
        RemoteIntent::Fetch,
    )
    .unwrap();
    let error = match source.credential(&request) {
        Ok(_) => panic!("mismatched username was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::Validation { .. }));
    assert!(!error.to_string().contains(SECRET));
}

#[test]
fn helper_non_default_port_must_match_authority() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf 'protocol=https\\nhost=example.test\\nusername=fixture-user\\npassword={SECRET}\\n'\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let request = CredentialRequest::for_remote_url(
        "https://example.test:8443/repository.git",
        None,
        request().allowed(),
        RemoteIntent::Fetch,
    )
    .unwrap();
    let error = match source.credential(&request) {
        Ok(_) => panic!("mismatched port was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::Validation { .. }));
}

#[test]
fn helper_output_cap_terminates_an_oversized_fill() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let long_password = "p".repeat(70_000);
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nprintf 'username=fixture-user\\npassword={long_password}\\n'\n"),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let error = match source.credential(&request()) {
        Ok(_) => panic!("oversized helper output was accepted"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("limit"));
}

fn ssh_request_without_user(agent: bool) -> CredentialRequest {
    CredentialRequest::for_remote_url(
        SSH_URL_WITHOUT_USER,
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: !agent,
            ssh_agent: agent,
            user_pass_plaintext: false,
        },
        RemoteIntent::Fetch,
    )
    .unwrap()
}

#[test]
fn ssh_url_without_user_uses_the_ssh_config_user() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let ssh = bin.join("ssh");
    std::fs::write(
        &ssh,
        "#!/bin/sh\ncase \"$*\" in *'-G git.corp.test'*) printf 'hostname git.corp.test\\nuser configured-user\\nport 22\\n'; exit 0 ;; esac\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("PATH", &bin) };
    let source = GitConfigCredentialSource::with_interaction(temp.path().to_path_buf(), false);
    assert!(matches!(
        source.credential(&ssh_request_without_user(true)),
        Ok(GitCredential::SshAgent { username }) if username == "configured-user"
    ));
    assert!(matches!(
        source.credential(&ssh_request_without_user(false)),
        Ok(GitCredential::Username { username }) if username == "configured-user"
    ));
}

#[test]
fn automatic_fetch_leaves_the_credential_store_untouched() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let log = temp.path().join("helper-actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n",
            log.display()
        ),
    );
    let global = temp.path().join("global.gitconfig");
    std::fs::write(&global, format!("[credential]\n\thelper = !{}\n", script.display())).unwrap();
    unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", &global) };
    let repository_path = temp.path().join("repository");
    git2::Repository::init(&repository_path).unwrap();

    let accepted =
        GitConfigCredentialSource::unattended(repository_path.clone(), Default::default());
    accepted.credential(&request()).unwrap();
    accepted.authenticated();
    let refused = GitConfigCredentialSource::unattended(repository_path, Default::default());
    refused.credential(&request()).unwrap();
    assert!(matches!(refused.credential(&request()), Err(Error::Authentication { .. })));
    refused.rejected();

    assert_eq!(accepted.take_warning(), None);
    assert_eq!(refused.take_warning(), None);
    let actions = std::fs::read_to_string(log).unwrap();
    assert_eq!(actions.lines().collect::<Vec<_>>(), ["get", "get"]);
}

#[test]
fn automatic_fetch_never_runs_a_repository_local_credential_helper() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository_path = temp.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let marker = temp.path().join("helper-ran");
    let script = helper_script(temp.path(), &format!("#!/bin/sh\ntouch '{}'\n", marker.display()));
    {
        let mut config = repository.config().unwrap();
        config.set_str("remote.origin.url", "https://example.test/repository.git").unwrap();
        config.set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*").unwrap();
        config.set_str("credential.helper", script.to_str().unwrap()).unwrap();
    }
    let source = GitConfigCredentialSource::unattended(repository_path.clone(), Default::default());
    let request = FetchRequest {
        remote_name: "origin".to_owned(),
        refspecs: vec!["+refs/heads/*:refs/remotes/origin/*".to_owned()],
        prune: false,
        download_tags: false,
    };
    let outcome = fetch_remote(
        repository_path.to_str().unwrap(),
        &request,
        &source,
        GitEnvironmentPolicy::HonourCaller,
    );
    assert!(matches!(
        outcome,
        Err(Error::AutomaticFetchRefused {
            reason: AutomaticFetchRefusal::RepositoryCredentialHelper,
            ref remote_name,
        }) if remote_name == "origin"
    ));
    assert!(!marker.exists());
}

#[test]
fn configured_helpers_run_without_the_git_program() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let programs = temp.path().join("programs");
    std::fs::create_dir(&programs).unwrap();
    let log = temp.path().join("helper-actions");
    let helper = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$2\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n\\n'; fi\n",
            log.display()
        ),
    );
    std::fs::rename(helper, programs.join("git-credential-fixture")).unwrap();
    unsafe { std::env::set_var("PATH", &programs) };
    assert!(std::process::Command::new("git").arg("version").output().is_err());
    let foreign = temp.path().join("foreign-helper-ran");
    {
        let mut config = repository.config().unwrap();
        config
            .set_str(
                "credential.https://other.test.helper",
                &format!("!: > '{}'; true", foreign.display()),
            )
            .unwrap();
        config.set_str("credential.https://example.test.helper", "fixture --quiet").unwrap();
    }
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let credential = source.credential(&request()).unwrap();
    assert!(
        matches!(credential, GitCredential::UserPassPlaintext { username, .. } if username == "fixture-user")
    );
    source.finish(true).unwrap();
    let actions = std::fs::read_to_string(log).unwrap();
    assert_eq!(actions.lines().collect::<Vec<_>>(), ["--quiet get", "--quiet store"]);
    assert!(!foreign.exists());
}

#[test]
fn a_missing_helper_is_named_and_does_not_hide_a_working_one() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let path = repository.workdir().unwrap().to_path_buf();
    repository.config().unwrap().set_str("credential.helper", "absent-fixture").unwrap();
    let source = GitConfigCredentialSource::with_interaction(path.clone(), false);
    let Err(error) = source.credential(&request()) else { panic!("a missing helper answered") };
    assert!(matches!(
        &error,
        Error::CredentialHelper { host, helper, failure: CredentialHelperFailure::NotFound }
            if host == "example.test" && helper == "git-credential-absent-fixture"
    ));

    let working = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nprintf 'username=fixture-user\\npassword={SECRET}\\n'\n"),
    );
    repository
        .config()
        .unwrap()
        .set_multivar("credential.helper", "^$", working.to_str().unwrap())
        .unwrap();
    let source = GitConfigCredentialSource::with_interaction(path, false);
    assert!(source.credential(&request()).is_ok());
}

fn write_credential_helpers(repository: &git2::Repository, helpers: &[String]) {
    use std::io::Write;
    let mut config =
        std::fs::OpenOptions::new().append(true).open(repository.path().join("config")).unwrap();
    writeln!(config, "[credential]\n\thelper =").unwrap();
    for helper in helpers {
        writeln!(config, "\thelper = {helper}").unwrap();
    }
}

#[test]
fn product_runs_without_git_on_path() {
    let name = test_support::this_test();
    if std::env::var(ISOLATED_TEST_PROCESS).as_deref() != Ok(name.as_str()) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let output = test_support::test_process(&name)
            .arg("--nocapture")
            .env(ISOLATED_TEST_PROCESS, &name)
            .env("GIT_CONFIG_GLOBAL", NULL_GIT_CONFIG)
            .env("GIT_CONFIG_SYSTEM", NULL_GIT_CONFIG)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("HOME", &home)
            .env("PATH", "")
            .env_remove("GIT_EXEC_PATH")
            .env_remove("GIT_ASKPASS")
            .env_remove("SSH_ASKPASS")
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let fixture = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n"
        ),
    );
    let store_file = temp.path().join("git-credentials");
    write_credential_helpers(
        &repository,
        &[format!("!{}", fixture.display()), format!("store --file={}", store_file.display())],
    );
    let seed = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let credential = seed.credential(&request()).unwrap();
    assert!(
        matches!(&credential, GitCredential::UserPassPlaintext { username, .. } if username == "fixture-user")
    );
    seed.finish(true).unwrap();
    assert!(store_file.exists());
    let permissions = std::fs::metadata(&store_file).unwrap().permissions();
    assert_eq!(permissions.mode() & 0o777, 0o600);

    write_credential_helpers(&repository, &[format!("store --file={}", store_file.display())]);
    let verify = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let replayed = verify.credential(&request()).unwrap();
    assert!(
        matches!(&replayed, GitCredential::UserPassPlaintext { username, .. } if username == "fixture-user")
    );
}
