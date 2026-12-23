use agents::{CLAUDE_CONFIG_DIR_KEY, GuestCommandSpec, GuestStdinMode, host_cli_environment};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use std::collections::BTreeSet;
use std::process::Command;

const TASK: &str = "do the thing";
const REFUSED_NAME: &str = "SSH_AUTH_SOCK";
const REFUSED_VALUE: &str = "gitvane-host-environment-test";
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
const ALLOWED_NAMES: &[&str] = &["PATH", "GIT_DIR", "GIT_WORK_TREE", CLAUDE_CONFIG_DIR_KEY];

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
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "host_cli_environment_carries_no_key_and_only_allowed_names"])
            .env(REFUSED_NAME, REFUSED_VALUE)
            .output()
            .expect("isolated environment test");
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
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
    let environment =
        host_cli_environment(&mut spec, &worktree, None).await.expect("host cli environment");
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
    assert!(host_cli_environment(&mut bare_spec, &worktree, None).await.is_err());
}
