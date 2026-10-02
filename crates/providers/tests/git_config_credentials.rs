#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIntent,
};
use providers::git_config_credentials::GitConfigCredentialSource;

const REMOTE_URL: &str = "https://example.test/repository.git";
const FIRST_REMOTE_URL: &str = "https://example.test/repository-a.git";
const SECOND_REMOTE_URL: &str = "https://example.test/repository-b.git";
const EXPECTED_CREDENTIAL_HELPER_ACTIONS: usize = 2;
const SECRET: &str = "helper-secret-never-print";
const PASSWORD_EXPIRY_GIT_VERSION: (u32, u32) = (2, 40);
const OAUTH_REFRESH_TOKEN_GIT_VERSION: (u32, u32) = (2, 41);
const HELPER_START_HANG_GUARD: Duration = Duration::from_secs(15);
const HELPER_CANCEL_HANG_GUARD: Duration = Duration::from_secs(10);
const BLOCKED_STDIN_HANG_GUARD: Duration = Duration::from_secs(8);
const BLOCKED_STDIN_CHILD_SLEEP_SECONDS: u64 = 12;
const MAX_CREDENTIAL_HELPER_INPUT_BYTES: usize = 64 * 1024 + 1;
const STORE_INPUT_TERMINATOR_BYTES: usize = "\n".len();
const MAX_CREDENTIAL_HELPER_OUTPUT_BYTES: usize =
    MAX_CREDENTIAL_HELPER_INPUT_BYTES - STORE_INPUT_TERMINATOR_BYTES;
const CREDENTIAL_INPUT_FRAME_BYTES: usize = "url=".len() + "\n\n".len();
const LONG_REMOTE_PREFIX: &str = "https://example.test/";
const LONG_REMOTE_CHARACTER: &str = "p";
const FILL_OUTPUT_PREFIX: &str =
    "protocol=https\nhost=example.test\nusername=fixture-user\npassword=";
const FILL_OUTPUT_SUFFIX: &str = "\n";
const SSH_URL_WITHOUT_USER: &str = "ssh://git.corp.test/repository.git";
const ISOLATED_TEST_PROCESS: &str = "GV_CREDENTIAL_ISOLATED_TEST";
const NULL_GIT_CONFIG: &str = "/dev/null";
const DISTINCT_REMOTE_COUNT: usize = 128;

fn isolated_test(directory: &Path) -> bool {
    let name = std::thread::current().name().unwrap().to_owned();
    if std::env::var(ISOLATED_TEST_PROCESS).as_deref() == Ok(name.as_str()) {
        return true;
    }
    let home = directory.join("home");
    std::fs::create_dir(&home).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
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
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

macro_rules! isolated_environment {
    ($directory:expr) => {
        if !isolated_test($directory) {
            return;
        }
    };
}

#[test]
fn credential_fixture_leaves_parent_environment_untouched() {
    const KEYS: [&str; 7] = [
        "PATH",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
        "HOME",
        "GIT_ASKPASS",
        "SSH_ASKPASS",
    ];
    let test_name = std::thread::current().name().unwrap().to_owned();
    if std::env::var(ISOLATED_TEST_PROCESS).as_deref() == Ok(test_name.as_str()) {
        assert_eq!(std::env::var("GIT_CONFIG_GLOBAL").unwrap(), NULL_GIT_CONFIG);
        assert_eq!(std::env::var("GIT_CONFIG_NOSYSTEM").unwrap(), "1");
        return;
    }
    let before: Vec<_> = KEYS.iter().map(std::env::var_os).collect();
    let temp = tempfile::tempdir().unwrap();
    assert!(!isolated_test(temp.path()));
    let after: Vec<_> = KEYS.iter().map(std::env::var_os).collect();
    assert_eq!(before, after);
}

fn request() -> CredentialRequest {
    request_for(REMOTE_URL)
}

fn request_for(url: &str) -> CredentialRequest {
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
fn process_group_kill_failure_is_preserved() {
    let result =
        providers::git_config_credentials::process_group_kill_result(Err(rustix::io::Errno::PERM));

    assert!(matches!(result, Err(shared_errors::Error::Validation { .. })));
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
fn incomplete_fill_is_a_missing_credential() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(temp.path(), "#!/bin/sh\nprintf 'username=fixture-user\\n'\n");
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let error = match source.credential(&request()) {
        Ok(_) => panic!("incomplete credential was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::MissingCredential { .. }));
}

#[test]
fn noninteractive_fill_honors_askpass_with_terminal_prompts_disabled() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        "#!/bin/sh\ncase \"$1\" in\n  Username*) printf 'fixture-user\\n' ;;\n  Password*) printf 'askpass-secret\\n' ;;\nesac\n",
    );
    unsafe { std::env::set_var("GIT_ASKPASS", script) };
    unsafe { std::env::set_var("GIT_TERMINAL_PROMPT", "1") };
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    assert!(
        matches!(source.credential(&request()).unwrap(), GitCredential::UserPassPlaintext { username, .. } if username == "fixture-user")
    );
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
    let source = std::sync::Arc::new(GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    ));
    let guard = source.operation_guard();
    let worker_source = std::sync::Arc::clone(&source);
    let (result_sender, result_receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        result_sender.send(worker_source.credential(&request())).unwrap();
    });
    let deadline = Instant::now() + HELPER_START_HANG_GUARD;
    while !entered.exists() {
        assert!(Instant::now() < deadline, "credential helper did not start");
        std::thread::yield_now();
    }
    drop(guard);
    let result = result_receiver.recv_timeout(HELPER_CANCEL_HANG_GUARD).unwrap();
    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == "git credential operation was cancelled"
    ));
    worker.join().unwrap();
}

#[test]
fn cancellation_interrupts_a_blocked_credential_stdin_write() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let entered = temp.path().join("git-entered");
    let git = bin.join("git");
    std::fs::write(
        &git,
        format!(
            "#!/bin/sh\nprintf entered > '{}'\nsleep {BLOCKED_STDIN_CHILD_SLEEP_SECONDS}\n",
            entered.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o700)).unwrap();
    let prior_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&prior_path)))
        .unwrap();
    unsafe { std::env::set_var("PATH", path) };
    let long_url = format!(
        "{LONG_REMOTE_PREFIX}{}",
        LONG_REMOTE_CHARACTER.repeat(
            MAX_CREDENTIAL_HELPER_INPUT_BYTES
                - CREDENTIAL_INPUT_FRAME_BYTES
                - LONG_REMOTE_PREFIX.len()
        )
    );
    assert_eq!(long_url.len() + CREDENTIAL_INPUT_FRAME_BYTES, MAX_CREDENTIAL_HELPER_INPUT_BYTES);
    let long_request = CredentialRequest::for_remote_url(
        &long_url,
        None,
        request().allowed(),
        RemoteIntent::Fetch,
    )
    .unwrap();
    let source = std::sync::Arc::new(GitConfigCredentialSource::with_interaction(
        temp.path().to_path_buf(),
        false,
    ));
    let guard = source.operation_guard();
    let worker_source = std::sync::Arc::clone(&source);
    let (result_sender, result_receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        result_sender.send(worker_source.credential(&long_request)).unwrap();
    });
    let deadline = Instant::now() + HELPER_START_HANG_GUARD;
    while !entered.exists() {
        assert!(Instant::now() < deadline, "credential helper did not start");
        std::thread::yield_now();
    }
    drop(guard);
    let result = result_receiver.recv_timeout(BLOCKED_STDIN_HANG_GUARD).unwrap();
    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == "git credential operation was cancelled"
    ));
    worker.join().unwrap();
}

#[test]
fn store_timeout_includes_a_blocked_credential_stdin_write() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let entered = temp.path().join("store-entered");
    let git = bin.join("git");
    let password = LONG_REMOTE_CHARACTER.repeat(
        MAX_CREDENTIAL_HELPER_OUTPUT_BYTES - FILL_OUTPUT_PREFIX.len() - FILL_OUTPUT_SUFFIX.len(),
    );
    let fill_output = format!("{FILL_OUTPUT_PREFIX}{password}{FILL_OUTPUT_SUFFIX}");
    assert_eq!(fill_output.len(), MAX_CREDENTIAL_HELPER_OUTPUT_BYTES);
    std::fs::write(
        &git,
        format!(
            "#!/bin/sh\nif [ \"$4\" = fill ]; then cat > /dev/null; printf '%s' '{fill_output}'; else printf entered > '{}'; sleep {BLOCKED_STDIN_CHILD_SLEEP_SECONDS}; fi\n",
            entered.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o700)).unwrap();
    let prior_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&prior_path)))
        .unwrap();
    unsafe { std::env::set_var("PATH", path) };
    let source = std::sync::Arc::new(GitConfigCredentialSource::with_interaction(
        temp.path().to_path_buf(),
        false,
    ));
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    let worker_source = std::sync::Arc::clone(&source);
    let (result_sender, result_receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        result_sender.send(worker_source.finish(true)).unwrap();
    });
    let deadline = Instant::now() + HELPER_START_HANG_GUARD;
    while !entered.exists() {
        assert!(Instant::now() < deadline, "credential store did not start");
        std::thread::yield_now();
    }
    let result = result_receiver.recv_timeout(BLOCKED_STDIN_HANG_GUARD).unwrap();
    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == "git credential helper timed out"
    ));
    worker.join().unwrap();
}

#[test]
fn helper_attributes_and_long_password_are_returned_to_store() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let stored = temp.path().join("stored");
    let password = "p".repeat(4096);
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={password}\\npassword_expiry_utc=4102444800\\noauth_refresh_token=refresh-canary\\n'; else cat > '{}'; fi\n",
            stored.display()
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(source.take_warning().is_none());
    let data = std::fs::read_to_string(stored).unwrap();
    let git_version = installed_git_version();
    assert_eq!(
        data.contains("password_expiry_utc=4102444800"),
        git_version >= PASSWORD_EXPIRY_GIT_VERSION
    );
    assert_eq!(
        data.contains("oauth_refresh_token=refresh-canary"),
        git_version >= OAUTH_REFRESH_TOKEN_GIT_VERSION
    );
    assert!(data.contains(&format!("password={password}")));
}

fn installed_git_version() -> (u32, u32) {
    let output = std::process::Command::new("git").arg("--version").output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let version = text.split_whitespace().nth(2).unwrap();
    let mut parts = version.split('.').map(|part| part.parse::<u32>().unwrap());
    (parts.next().unwrap(), parts.next().unwrap())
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
fn two_connection_rejection_erases_once_without_refill() {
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
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.finish(false).unwrap();
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().collect::<Vec<_>>(), ["get", "erase"]);
}

#[test]
fn repeated_callback_rejects_cached_credential() {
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
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    assert!(matches!(
        source.credential(&request()),
        Err(shared_errors::Error::Authentication { .. })
    ));
    let actions = std::fs::read_to_string(log).unwrap();
    assert_eq!(actions.lines().collect::<Vec<_>>(), ["get", "erase"]);
}

#[test]
fn credential_cache_evicts_old_urls_after_reaching_its_bound() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let log = temp.path().join("helper-actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf '%s\\n' \"$1\" >> '{}'; printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n",
            log.display()
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    let mut requested_remote_count = 0;
    for index in 0..DISTINCT_REMOTE_COUNT {
        let url = format!("https://example.test/repository-{index}.git");
        let request =
            CredentialRequest::for_remote_url(&url, None, request().allowed(), RemoteIntent::Fetch)
                .unwrap();
        assert!(matches!(
            source.credential(&request).unwrap(),
            GitCredential::UserPassPlaintext { .. }
        ));
        source.finish(true).unwrap();
        requested_remote_count += 1;
    }
    let oldest_url = "https://example.test/repository-0.git";
    let oldest_request = CredentialRequest::for_remote_url(
        oldest_url,
        None,
        request().allowed(),
        RemoteIntent::Fetch,
    )
    .unwrap();
    assert!(matches!(
        source.credential(&oldest_request).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    let actions = std::fs::read_to_string(log).unwrap();
    let observed: Vec<_> = actions.lines().collect();
    assert!(observed.len() >= requested_remote_count);
    assert_eq!(observed.len(), requested_remote_count + 1);
}

#[test]
fn store_failure_is_a_warning_after_authentication() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; else sleep 6; fi\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(source.take_warning().is_some());
}

#[test]
fn interactive_store_waits_for_helper_completion() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let stored = temp.path().join("stored");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; else sleep 6; cat > '{}'; fi\n",
            stored.display()
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        true,
    );
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(source.take_warning().is_none());
    assert!(std::fs::read_to_string(stored).unwrap().contains(SECRET));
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

#[test]
fn fill_can_exceed_the_store_timeout() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nsleep 6\nprintf 'username=fixture-user\\npassword={SECRET}\\n'\n"),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::with_interaction(
        repository.workdir().unwrap().to_path_buf(),
        false,
    );
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
}

#[test]
fn ssh_callback_supplies_agent_for_libgit2_paths() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let source = GitConfigCredentialSource::with_interaction(temp.path().to_path_buf(), false);
    let request = CredentialRequest::for_remote_url(
        "ssh://git@example.test/repository.git",
        Some("git"),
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
        source.credential(&request),
        Ok(GitCredential::SshAgent { username }) if username == "git"
    ));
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
fn ssh_url_without_user_falls_back_to_the_local_account_without_ssh() {
    let temp = tempfile::tempdir().unwrap();
    isolated_environment!(temp.path());
    let account = std::process::Command::new("id").arg("-un").output().unwrap();
    assert!(account.status.success());
    let expected = String::from_utf8(account.stdout).unwrap().trim().to_owned();
    assert!(!expected.is_empty());
    let bin = temp.path().join("empty-bin");
    std::fs::create_dir(&bin).unwrap();
    unsafe { std::env::set_var("PATH", &bin) };
    let source = GitConfigCredentialSource::with_interaction(temp.path().to_path_buf(), false);
    assert!(matches!(
        source.credential(&ssh_request_without_user(true)),
        Ok(GitCredential::SshAgent { username }) if username == expected
    ));
}
