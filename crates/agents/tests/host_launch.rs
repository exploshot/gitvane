use agents::{
    CLAUDE_CONFIG_DIR_KEY, CODEX_HOME_KEY, GuestCommandSpec, GuestStdinMode, HostKeyLease,
    HostKeyRunCredential, host_cli_environment,
};
use git_engine::CloneCancelHandle;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

const TASK: &str = "do the thing";
const REFUSED_NAME: &str = "SSH_AUTH_SOCK";
const REFUSED_VALUE: &str = "gitvane-host-environment-test";
const RUN_VALUE: &str = "gitvane-host-key-run-test";
const BASE_URL: &str = "http://127.0.0.1:43175/v1";
const INHERITED_NAMES: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "TERM",
    "TMPDIR",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "SSL_CERT_FILE",
    "NIX_SSL_CERT_FILE",
    "SSL_CERT_DIR",
];
const ALLOWED_NAMES: &[&str] =
    &["PATH", "GIT_DIR", "GIT_WORK_TREE", CLAUDE_CONFIG_DIR_KEY, "ANTHROPIC_CONFIG_DIR"];

fn spec_with_environment(environment: Vec<(String, String)>) -> GuestCommandSpec {
    GuestCommandSpec {
        program: "/bin/claude",
        arguments: Vec::new(),
        environment,
        stdin: Vec::new(),
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input: AgentRunInput::new(BoundedText::new(TASK.to_owned()).expect("task text"), vec![])
            .expect("run input"),
        resume_session: None,
    }
}

#[tokio::test]
async fn host_cli_environment_carries_no_key_and_only_allowed_names() {
    if std::env::var_os(REFUSED_NAME).as_deref() != Some(std::ffi::OsStr::new(REFUSED_VALUE)) {
        let output = git_fixtures::test_process(&git_fixtures::this_test())
            .env(REFUSED_NAME, REFUSED_VALUE)
            .output()
            .expect("isolated environment test");
        git_fixtures::assert_one_test_ran(&output);
        return;
    }
    let (_root, repo) = git_fixtures::repository();
    git_fixtures::commit_file_at(&repo, "file.txt", "content");
    let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
    let mut spec = spec_with_environment(vec![
        (CLAUDE_CONFIG_DIR_KEY.to_owned(), "/accounts/alice/claude".to_owned()),
        ("ANTHROPIC_API_KEY".to_owned(), "leaked-key".to_owned()),
        ("GITVANE_EGRESS_ACCOUNT_ID".to_owned(), "acct-1".to_owned()),
    ]);
    let environment = host_cli_environment(&mut spec, &worktree, None, &CloneCancelHandle::new())
        .await
        .expect("host cli environment");
    let mut expected: BTreeSet<_> = std::env::vars_os()
        .map(|(name, _)| name.into_string().expect("environment name"))
        .filter(|name| INHERITED_NAMES.contains(&name.as_str()) || name.starts_with("LC_"))
        .collect();
    expected.extend(ALLOWED_NAMES.iter().map(|name| (*name).to_owned()));
    let actual: BTreeSet<_> = environment
        .iter()
        .map(|(name, _)| name.to_str().expect("child environment name").to_owned())
        .collect();
    assert!(environment.len() >= 4, "host environment must include generated entries");
    assert_eq!(environment.len(), actual.len(), "duplicate environment names");
    assert_eq!(actual, expected);
    let mut bare_spec = spec_with_environment(Vec::new());
    assert!(
        host_cli_environment(&mut bare_spec, &worktree, None, &CloneCancelHandle::new())
            .await
            .is_err()
    );
}

fn credential(root: &Path, base: &str, value: &str) -> HostKeyRunCredential {
    let directory = root.join("key-account");
    std::fs::create_dir(&directory).expect("config directory");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
        .expect("config permissions");
    let lease = TestLease { base: base.to_owned(), value: value.to_owned() };
    HostKeyRunCredential::new(Box::new(lease), directory).expect("private run configuration")
}

struct TestLease {
    base: String,
    value: String,
}

impl HostKeyLease for TestLease {
    fn base_url(&self) -> &str {
        &self.base
    }

    fn run_value(&self) -> &str {
        &self.value
    }

    fn revoke(&self) {}

    fn refusal(&self) -> tokio::sync::watch::Receiver<Option<shared_errors::Error>> {
        tokio::sync::watch::channel(None).1
    }
}

fn assert_key_environment(
    environment: &[(OsString, OsString)],
    credential: &HostKeyRunCredential,
    key: &str,
    config_key: &str,
) {
    assert!(!environment.is_empty());
    assert_eq!(
        environment.iter().filter(|(_, value)| value.as_os_str() == OsStr::new(RUN_VALUE)).count(),
        1
    );
    let names: BTreeSet<_> = environment.iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), environment.len(), "duplicate environment names");
    assert!(environment.contains(&(OsString::from(key), OsString::from(RUN_VALUE))));
    assert!(environment.contains(&(
        OsString::from(config_key),
        credential.config_directory().as_os_str().to_owned(),
    )));
    let metadata =
        std::fs::symlink_metadata(credential.config_directory()).expect("config metadata");
    assert!(credential.config_directory().is_absolute());
    assert!(metadata.is_dir());
    assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
    assert_eq!(metadata.mode() & 0o7777, 0o700);
    assert!(
        std::fs::read_dir(credential.config_directory()).expect("config entries").next().is_none()
    );
}

#[tokio::test]
async fn claude_key_run_keeps_value_in_environment_and_uses_private_config() {
    let (_root, repo) = git_fixtures::repository();
    git_fixtures::commit_file_at(&repo, "file.txt", "content");
    let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
    let config_root = tempfile::tempdir().expect("config root");
    let credential = credential(config_root.path(), BASE_URL, RUN_VALUE);
    let mut spec = spec_with_environment(Vec::new());
    let environment =
        host_cli_environment(&mut spec, &worktree, Some(&credential), &CloneCancelHandle::new())
            .await
            .expect("Claude key environment");
    assert_key_environment(&environment, &credential, "ANTHROPIC_API_KEY", CLAUDE_CONFIG_DIR_KEY);
    assert!(environment.contains(&("ANTHROPIC_BASE_URL".into(), BASE_URL.into())));
    assert_eq!(spec.arguments.first().map(String::as_str), Some("--settings"));
}

#[tokio::test]
async fn codex_key_run_keeps_value_in_environment_and_url_in_provider_arguments() {
    let (_root, repo) = git_fixtures::repository();
    git_fixtures::commit_file_at(&repo, "file.txt", "content");
    let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
    let config_root = tempfile::tempdir().expect("config root");
    let credential = credential(config_root.path(), BASE_URL, RUN_VALUE);
    let mut spec = spec_with_environment(Vec::new());
    spec.program = "/bin/codex";
    spec.arguments = vec!["exec".to_owned(), "-".to_owned()];
    let environment =
        host_cli_environment(&mut spec, &worktree, Some(&credential), &CloneCancelHandle::new())
            .await
            .expect("Codex key environment");
    assert_key_environment(&environment, &credential, "OPENAI_API_KEY", CODEX_HOME_KEY);
    assert_eq!(
        spec.arguments,
        vec![
            "-c".to_owned(),
            "model_provider=\"gitvane_key\"".to_owned(),
            "-c".to_owned(),
            format!(
                "model_providers.gitvane_key={{name=\"GitVane\",base_url=\"{BASE_URL}\",env_key=\"OPENAI_API_KEY\",wire_api=\"responses\",requires_openai_auth=false,supports_websockets=false}}"
            ),
            "-c".to_owned(),
            "web_search=\"disabled\"".to_owned(),
            "exec".to_owned(),
            "-".to_owned(),
        ]
    );
    assert!(!spec.arguments.is_empty());
    assert!(spec.arguments.iter().all(|argument| !argument.contains(RUN_VALUE)));
    assert_eq!(
        environment.iter().filter(|(_, value)| value.as_os_str() == OsStr::new(BASE_URL)).count(),
        0
    );
}

#[tokio::test]
async fn host_run_refusals_leave_git_directory_and_arguments_untouched() {
    use AgentToolingRejection::{
        HostKeyConfigurationRejected, HostKeyCredentialInvalid, HostKeyProgramUnsupported,
        HostProfileRequired,
    };
    for (program, base, value, config_key, key_run, reason) in [
        ("/bin/agy", BASE_URL, RUN_VALUE, None, true, HostKeyProgramUnsupported),
        ("/bin/other", BASE_URL, RUN_VALUE, None, true, HostKeyProgramUnsupported),
        ("/bin/claude", BASE_URL, "", None, true, HostKeyCredentialInvalid),
        ("/bin/codex", "", RUN_VALUE, None, true, HostKeyCredentialInvalid),
        (
            "/bin/claude",
            BASE_URL,
            RUN_VALUE,
            Some(CLAUDE_CONFIG_DIR_KEY),
            true,
            HostKeyConfigurationRejected,
        ),
        (
            "/bin/codex",
            BASE_URL,
            RUN_VALUE,
            Some(CODEX_HOME_KEY),
            true,
            HostKeyConfigurationRejected,
        ),
        ("/bin/claude", BASE_URL, RUN_VALUE, None, false, HostProfileRequired),
    ] {
        let (_root, repo) = git_fixtures::repository();
        git_fixtures::commit_file_at(&repo, "file.txt", "content");
        let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
        let config_root = tempfile::tempdir().expect("config root");
        let credential = credential(config_root.path(), base, value);
        let mut spec = spec_with_environment(
            config_key.into_iter().map(|key| (key.to_owned(), "/user/config".to_owned())).collect(),
        );
        spec.program = program;
        let key_run = if key_run { Some(&credential) } else { None };
        assert!(
            matches!(host_cli_environment(&mut spec, &worktree, key_run, &CloneCancelHandle::new()).await,
            Err(Error::AgentTooling { reason: actual }) if actual == reason),
            "{program}: {reason}"
        );
        assert!(
            !worktree
                .join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY)
                .try_exists()
                .expect("staged directory lookup")
        );
        assert_eq!(spec.arguments, Vec::<String>::new());
    }
}

#[tokio::test]
async fn host_key_run_refuses_a_nonprivate_or_worktree_config_directory() {
    for inside in [false, true] {
        let (_root, repo) = git_fixtures::repository();
        git_fixtures::commit_file_at(&repo, "file.txt", "content");
        let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
        let config_root = tempfile::tempdir().expect("config root");
        let root = if inside { worktree.as_path() } else { config_root.path() };
        let credential = credential(root, BASE_URL, RUN_VALUE);
        if inside {
            assert!(credential.config_directory().starts_with(&worktree));
        } else {
            std::fs::set_permissions(
                credential.config_directory(),
                std::fs::Permissions::from_mode(0o755),
            )
            .expect("config permissions");
        }
        let mut spec = spec_with_environment(Vec::new());
        assert!(matches!(
            host_cli_environment(
                &mut spec,
                &worktree,
                Some(&credential),
                &CloneCancelHandle::new()
            )
            .await,
            Err(Error::AgentTooling {
                reason: AgentToolingRejection::HostKeyConfigurationRejected
            })
        ));
        assert!(
            !worktree
                .join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY)
                .try_exists()
                .expect("staged directory lookup")
        );
    }
}
