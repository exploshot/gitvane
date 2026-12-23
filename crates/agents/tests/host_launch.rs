use agents::{CLAUDE_CONFIG_DIR_KEY, GuestCommandSpec, GuestStdinMode, host_cli_environment};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use std::ffi::OsStr;

const TASK: &str = "do the thing";
const REFUSED_PREFIXES: &[&str] = &["ANTHROPIC_", "OPENAI_", "GITVANE_EGRESS"];
const ALLOWED_NAMES: &[&str] = &["GIT_DIR", "GIT_WORK_TREE", CLAUDE_CONFIG_DIR_KEY];

fn spec_with_environment(environment: Vec<(String, String)>) -> GuestCommandSpec {
    GuestCommandSpec {
        program: "claude",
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
    let (_root, repo) = git_fixtures::repository();
    git_fixtures::commit_file_at(&repo, "file.txt", "content");
    let worktree = repo.workdir().expect("workdir").canonicalize().expect("canonical worktree");
    let spec = spec_with_environment(vec![
        (CLAUDE_CONFIG_DIR_KEY.to_owned(), "/accounts/alice/claude".to_owned()),
        ("ANTHROPIC_API_KEY".to_owned(), "leaked-key".to_owned()),
        ("GITVANE_EGRESS_ACCOUNT_ID".to_owned(), "acct-1".to_owned()),
    ]);
    let environment =
        host_cli_environment(&spec, &worktree, None).await.expect("host cli environment");
    for (key, _) in &environment {
        let key = key.to_string_lossy();
        assert!(
            !REFUSED_PREFIXES.iter().any(|prefix| key.starts_with(prefix)),
            "refused key leaked into child environment: {key}"
        );
    }
    for name in ALLOWED_NAMES {
        assert!(
            environment.iter().any(|(key, _)| key.as_os_str() == OsStr::new(name)),
            "missing required environment entry: {name}"
        );
    }
    let bare_spec = spec_with_environment(Vec::new());
    assert!(host_cli_environment(&bare_spec, &worktree, None).await.is_err());
}
