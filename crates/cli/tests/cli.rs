use crate::common;

use clap::{Parser, error::ErrorKind};
use common::{assert_failure, gv};
use gitvane_cli::commands;
use gitvane_cli::commands::insights::{self, InsightsCommand};
use gitvane_cli::commands::worktree::WorktreeCommand;
use gitvane_cli::{Cli, Command, GlobalArgs};
use std::ffi::OsString;
use std::path::Path;

const BROKEN_REF_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn hotspots_accept_since_and_json_in_both_global_positions() {
    let forms = [
        ["gv", "insights", "hotspots", "--since", "1700000000", "--json"],
        ["gv", "--json", "insights", "hotspots", "--since", "1700000000"],
    ];
    assert_eq!(forms.len(), 2);
    for arguments in forms {
        let parsed = Cli::try_parse_from(arguments).expect("hotspot command parses");
        assert!(parsed.global.json);
        assert_eq!(
            parsed.command,
            Command::Insights { command: InsightsCommand::Hotspots { since: Some(1_700_000_000) } }
        );
    }
}

#[test]
fn owners_accept_since_and_json_in_both_global_positions() {
    let forms = [
        ["gv", "insights", "owners", "--since", "1700000000", "--json"],
        ["gv", "--json", "insights", "owners", "--since", "1700000000"],
    ];
    assert_eq!(forms.len(), 2);
    for arguments in forms {
        let parsed = Cli::try_parse_from(arguments).expect("owner command parses");
        assert!(parsed.global.json);
        assert_eq!(
            parsed.command,
            Command::Insights { command: InsightsCommand::Owners { since: Some(1_700_000_000) } }
        );
    }
}

#[test]
fn owners_json_reports_uncovered_hotspot_files_without_people() {
    let fixture = common::repository();
    fixture
        .repo
        .remote("origin", "https://github.com/team/project.git")
        .expect("GitHub remote configured");
    std::fs::write(
        fixture.path.join(common::TRACKED),
        "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven\ntwelve\n",
    )
    .expect("hotspot file changed");
    let mut index = fixture.repo.index().expect("repository index");
    index.add_path(Path::new(common::TRACKED)).expect("hotspot staged");
    index.write().expect("index written");
    let tree = fixture.repo.find_tree(index.write_tree().expect("tree written")).expect("tree");
    let parent = fixture.repo.find_commit(fixture.head).expect("parent");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "hotspot", &tree, &[&parent])
        .expect("hotspot committed");
    let (exit, reply) = common::json_in(&fixture.path, ["insights", "owners", "--since", "0"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["state"], "available");
    let files = reply["result"]["files"].as_array().expect("uncovered files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], common::TRACKED);
    assert!(reply["result"].get("owners").is_none());
    std::fs::write(fixture.path.join("CODEOWNERS"), "* @team\n").expect("CODEOWNERS written");
    let (exit, covered) = common::json_in(&fixture.path, ["insights", "owners", "--since", "0"]);
    assert_eq!(exit, 0);
    assert_eq!(covered["result"]["state"], "available");
    assert_eq!(covered["result"]["files"].as_array().expect("covered files").len(), 0);
}

#[test]
fn owners_json_reports_unknown_provider_as_typed_unavailable() {
    let fixture = common::repository();
    let (exit, reply) = common::json_in(&fixture.path, ["insights", "owners", "--since", "0"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["state"], "unavailable");
    assert_eq!(reply["result"]["reason"], "ownership syntax unknown");
    let reference = fixture.path.join(".git/refs/heads/broken");
    std::fs::write(reference, format!("{BROKEN_REF_OID}\n")).expect("broken history ref");
    assert!(git_engine::get_commit_graph(fixture.path.to_str().expect("repository path")).is_err());
    let (exit, reply) = common::json_in(&fixture.path, ["insights", "owners", "--since", "0"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure");
    assert!(reply.get("result").is_none());
}

#[test]
fn owners_json_reports_typed_unavailable_for_missing_repository() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let (exit, reply) = common::json_in(&missing, ["insights", "owners", "--since", "0"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["state"], "repositoryUnavailable");
    assert!(!reply["result"]["reason"].as_str().expect("reason").is_empty());
    let opened = gitvane_cli::target::Local::open(
        missing.clone(),
        missing.clone(),
        directory.path().to_path_buf(),
        false,
        false,
        None,
    );
    assert!(matches!(opened, Err(error) if error.code() == "repository_path_unavailable"));
}

#[test]
fn hotspots_json_exposes_repository_scoped_file_churn() {
    let fixture = common::repository();
    let (exit, reply) = common::json_in(&fixture.path, ["insights", "hotspots", "--since", "0"]);
    assert_eq!(exit, 0);
    let files = reply["result"]["files"].as_array().expect("hotspot file array");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], common::TRACKED);
    assert_eq!(files[0]["insertions"], 1);
    assert_eq!(files[0]["commitCount"], 1);
    assert_eq!(reply["result"]["state"], "available");
}

#[test]
fn hotspots_json_reports_unavailable_when_repository_path_is_missing() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let (exit, reply) = common::json_in(&missing, ["insights", "hotspots", "--since", "0"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["state"], "unavailable");
    assert!(!reply["result"]["reason"].as_str().expect("reason").is_empty());
}

#[test]
fn hotspots_json_reports_unavailable_when_history_status_fails() {
    let fixture = common::repository();
    let reference = fixture.path.join(".git/refs/heads/broken");
    std::fs::write(reference, format!("{BROKEN_REF_OID}\n")).expect("broken history ref");
    assert!(git_engine::get_commit_graph(fixture.path.to_str().expect("repository path")).is_err());
    let (exit, reply) = common::json_in(&fixture.path, ["insights", "hotspots", "--since", "0"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure");
    assert!(reply.get("result").is_none());
}

#[test]
fn hotspots_cli_preserves_transient_read_states() {
    let cases = [
        (workspace_runtime::file_hotspots::FileHotspots::IndexBuilding, "indexing"),
        (workspace_runtime::file_hotspots::FileHotspots::SnapshotReplaced, "changed"),
    ];
    assert!(cases.len() > 0);
    for (state, text) in cases {
        let output = insights::present(state).expect("typed hotspot output");
        assert_eq!(output.command, "insights.hotspots");
        assert!(output.text.contains(text));
        assert!(!output.text.contains("Unavailable:"));
        assert_ne!(output.result["state"], "unavailable");
        assert_eq!(output.exit_code(), 0);
    }
}

#[test]
fn hotspots_remote_loss_during_shutdown_stays_unavailable() {
    let initial = insights::unavailable("remote session lost during read".to_owned())
        .expect("typed unavailable output");
    let shutdown = shared_errors::Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure = insights::settle(Ok(initial), Err(shutdown))
        .expect_err("shutdown failure must remain typed");
    assert_eq!(failure.code(), "repo");
}

#[test]
fn hotspots_shutdown_failure_does_not_report_available_files() {
    let available = gitvane_cli::Output::new(
        "insights.hotspots",
        &serde_json::json!({ "state": "available", "since": 0, "files": [{ "path": "src/request.ts" }] }),
        "src/request.ts\n".to_owned(),
    )
    .expect("available output");
    let shutdown = shared_errors::Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure = insights::settle(Ok(available), Err(shutdown))
        .expect_err("shutdown failure must remain typed");
    assert_eq!(failure.code(), "repo");
}

#[test]
fn owners_shutdown_failure_does_not_report_available_files() {
    let available = gitvane_cli::Output::new(
        "insights.owners",
        &serde_json::json!({ "state": "available", "files": [{ "path": "src/request.ts" }] }),
        "src/request.ts\n".to_owned(),
    )
    .expect("available output");
    let shutdown = shared_errors::Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure = insights::settle(Ok(available), Err(shutdown))
        .expect_err("shutdown failure must remain typed");
    assert_eq!(failure.code(), "repo");
    let failure = insights::unavailable_command(
        &InsightsCommand::Owners { since: Some(0) },
        shared_errors::Error::Repo {
            operation: "ownership_read",
            path: None,
            detail: "repository configuration failed".to_owned(),
        }
        .into(),
    )
    .expect_err("ownership read failure must remain typed");
    assert_eq!(failure.code(), "repo");
    let output = insights::unavailable_command(
        &InsightsCommand::Owners { since: Some(0) },
        shared_errors::Error::ProviderRepositoryNotAdmitted {
            repository: "missing remote grant".to_owned(),
        }
        .into(),
    )
    .expect("missing remote grant is typed repository loss");
    assert_eq!(output.result["state"], "repositoryUnavailable");
}

#[tokio::test]
async fn hotspots_dispatch_keeps_shutdown_failure_typed_unavailable() {
    let fixture = common::repository();
    let global = GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() };
    let shutdown = shared_errors::Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure = commands::run_with_close(
        Command::Insights { command: InsightsCommand::Hotspots { since: Some(0) } },
        &global,
        |target| async move {
            target.close().await.expect("fixture shutdown");
            Err(shutdown)
        },
    )
    .await
    .expect_err("shutdown failure must remain typed");
    assert_eq!(failure.code(), "repo");
}

#[test]
fn non_pipe_stdout_and_closed_stderr_write_errors_remain_typed() {
    struct FailingWriter(std::io::ErrorKind);

    impl std::io::Write for FailingWriter {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(self.0.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let stdout = gitvane_cli::output::write_output(
        FailingWriter(std::io::ErrorKind::PermissionDenied),
        "payload",
    )
    .unwrap_err();
    let stderr =
        gitvane_cli::output::write_error(FailingWriter(std::io::ErrorKind::BrokenPipe), "payload")
            .unwrap_err();
    assert!(matches!(stdout, shared_errors::Error::Repo { operation: "cli_output_write", .. }));
    assert!(matches!(stderr, shared_errors::Error::Repo { operation: "cli_output_write", .. }));
}

#[test]
fn human_git_output_escapes_terminal_controls_and_json_keeps_raw_values() {
    use gitvane_cli::reply::{Output, Reply};

    let raw = "remote\u{001b}[31mred\u{0007}\r\nnext";
    let output =
        Output::new("fetch", &serde_json::json!({ "stderr": raw }), raw.to_owned()).unwrap();
    let safe = gitvane_cli::output::terminal_safe(&output.text);
    assert_eq!(safe, "remote\\u{1b}[31mred\\u{7}\\r\nnext");
    let json = serde_json::to_value(Reply::from_output(&output)).unwrap();
    assert_eq!(json["result"]["stderr"], raw);
}

#[test]
fn host_failure_preserves_runtime_code_in_json_reply() {
    use gitvane_cli::reply::{Failure, Reply};
    use shared_errors::ErrorClass;

    let failure = Failure::Host {
        code: "remote_host_unavailable".to_owned(),
        class: ErrorClass::Unavailable,
        message: "remote session ended".to_owned(),
    };
    let reply = serde_json::to_value(Reply::failure(&failure)).unwrap();
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "remote_host_unavailable");
    assert_eq!(reply["class"], "unavailable");
}

#[test]
fn terminal_output_escapes_bidirectional_formatting_characters() {
    let raw = "before\u{202e}reversed\u{2066}isolated\u{2069}after";
    assert_eq!(
        gitvane_cli::output::terminal_safe(raw),
        "before\\u{202e}reversed\\u{2066}isolated\\u{2069}after"
    );
}

#[test]
fn global_options_parse_before_or_after_the_subcommand() {
    let expected = Cli {
        global: GlobalArgs {
            interactive_credentials: false,
            repo: Some("repo with spaces".into()),
            json: true,
            remote: None,
            daemon: None,
            grant: None,
        },
        command: Command::Worktree { command: WorktreeCommand::List },
    };
    let forms = [
        vec!["gv", "worktree", "list", "--repo", "repo with spaces", "--json"],
        vec!["gv", "--json", "worktree", "list", "--repo", "repo with spaces"],
        vec!["gv", "--repo=repo with spaces", "worktree", "list", "--json"],
    ];
    assert_eq!(forms.len(), 3);
    for arguments in forms {
        assert_eq!(Cli::try_parse_from(arguments).unwrap(), expected);
    }
    let remote =
        Cli::try_parse_from(["gv", "status", "--remote", "/run/gv", "--grant", "main"]).unwrap();
    assert_eq!(remote.global.remote, Some("/run/gv".into()));
    assert_eq!(remote.global.grant.as_deref(), Some("main"));
    assert_eq!(remote.global.repo, None);
}

#[test]
fn clap_rejects_missing_duplicate_empty_conflicting_and_unsupported_arguments() {
    let invalid = [
        vec!["gv"],
        vec!["gv", "stack", "submit"],
        vec!["gv", "worktree", "list", "--repo", "", "--json"],
        vec!["gv", "worktree", "list", "--repo", "repo", "--force"],
        vec!["gv", "worktree", "list", "--json", "--json"],
        vec!["gv", "worktree", "list", "--repo", "repo", "--repo", "other"],
        vec!["gv", "status", "--grant", "main"],
        vec!["gv", "status", "--remote", "/run/gv"],
        vec!["gv", "status", "--remote", "/run/gv", "--grant", ""],
        vec!["gv", "status", "--repo", "repo", "--remote", "/run/gv", "--grant", "main"],
    ];
    assert_eq!(invalid.len(), 10);
    for arguments in invalid {
        assert!(Cli::try_parse_from(arguments.clone()).is_err(), "{arguments:?}");
    }
}

#[test]
fn clap_help_and_version_are_successful_display_requests() {
    assert_eq!(Cli::try_parse_from(["gv", "--help"]).unwrap_err().kind(), ErrorKind::DisplayHelp);
    assert_eq!(
        Cli::try_parse_from(["gv", "worktree", "list", "--help"]).unwrap_err().kind(),
        ErrorKind::DisplayHelp
    );
    assert_eq!(
        Cli::try_parse_from(["gv", "--version"]).unwrap_err().kind(),
        ErrorKind::DisplayVersion
    );
}

#[test]
fn binary_refusals_carry_stable_codes_classes_and_exit_codes() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    let cases: Vec<(Vec<OsString>, &str, &str, i32)> = vec![
        (vec!["stack".into(), "submit".into(), "--json".into()], "validation", "invalid_input", 2),
        (
            vec![
                "worktree".into(),
                "list".into(),
                "--repo".into(),
                missing.clone().into(),
                "--json".into(),
            ],
            "repository_path_unavailable",
            "not_found",
            i32::from(gitvane_cli::reply::EXIT_NOT_FOUND),
        ),
        (
            vec![
                "status".into(),
                "--remote".into(),
                missing.into(),
                "--grant".into(),
                "main".into(),
                "--json".into(),
            ],
            "remote_transport",
            "transport",
            8,
        ),
    ];
    assert_eq!(cases.len(), 3);
    for (arguments, code, class, exit_code) in cases {
        let output = gv(&arguments);
        assert_eq!(output.status.code(), Some(exit_code), "{arguments:?}");
        assert!(output.stderr.is_empty());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&reply, code, class);
    }
}

fn assert_json_value_parser_failure(arguments: &[&str], argument_name: &str) {
    let output = gv(arguments);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    let reply: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().unwrap();
    assert_eq!(
        message,
        format!("validation rejected input: {argument_name}: argument must not be empty")
    );
    assert!(!message.contains('\n'));
    assert!(!message.contains("--help"));
}

#[test]
fn json_pr_show_empty_id_uses_clean_value_parser_error() {
    assert_json_value_parser_failure(&["--json", "pr", "show", ""], "<ID>");
    let human = gv(["pr", "show", ""]);
    assert_eq!(human.status.code(), Some(2));
    assert!(human.stdout.is_empty());
    let stderr = String::from_utf8(human.stderr).unwrap();
    assert!(stderr.contains("invalid value '' for '<ID>'"));
    assert!(stderr.contains("For more information, try '--help'."));
}

#[test]
fn json_review_draft_empty_payload_uses_clean_value_parser_error() {
    assert_json_value_parser_failure(
        &["--json", "review", "draft", "--payload", ""],
        "--payload <JSON>",
    );
}

#[test]
fn binary_help_version_and_human_errors_follow_clap_conventions() {
    let help = gv(["worktree", "list", "--help"]);
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for option in ["--repo <DIRECTORY>", "--json", "--remote <RUNTIME_DIR>", "--grant <LABEL>"] {
        assert!(text.contains(option), "{option}");
    }
    assert!(help.stderr.is_empty());
    let version = gv(["--version"]);
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap(),
        format!("gv {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(version.stderr.is_empty());
    let invalid = gv(["unsupported"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8(invalid.stderr).unwrap().contains("unrecognized subcommand"));
}

#[test]
fn remote_revert_mainline_refusal_keeps_git_diagnostic_and_exit() {
    use gitvane_cli::reply::{EXIT_GIT_MAINLINE_REQUIRED, Failure};
    use shared_types::remote_protocol::{
        JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
        RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode,
    };
    let oid = "a".repeat(40);
    let diagnostic = format!("commit {oid} is a merge but no -m option was given");
    let response = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::RevertMainlineRequired,
            message: ProtocolText::try_from(diagnostic.clone()).unwrap(),
            data: None,
            git_exit: None,
            typed: None,
        },
    };
    let failure = Failure::from_rpc(response);
    assert_eq!(failure.exit_code(), EXIT_GIT_MAINLINE_REQUIRED);
    assert_eq!(failure.message(), diagnostic);
}

#[test]
fn remote_git_exit_preserves_status_and_output() {
    use gitvane_cli::reply::Failure;
    use shared_types::remote_protocol::{
        JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGitExit, RemoteGrantId,
        RemoteIncarnationId, RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure,
        RpcFailureCode,
    };
    let stderr = "error: tag 'missing-tag' not found.\n";
    let response = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::GitExit,
            message: ProtocolText::try_from("Git command failed".to_owned()).unwrap(),
            data: None,
            git_exit: Some(RemoteGitExit {
                exit_code: 128,
                stdout: String::new(),
                stderr: stderr.to_owned(),
                stdout_truncated: false,
                stderr_truncated: false,
            }),
            typed: None,
        },
    };
    let failure = Failure::from_rpc(response);
    assert_eq!(failure.exit_code(), 128);
    assert_eq!(failure.git_output(), Some(("", stderr)));
    assert_eq!(failure.code(), "git_exit");
}

#[cfg(unix)]
#[test]
fn remote_git_exit_marks_hook_output_omitted_after_prefix() {
    use gitvane_cli::reply::Failure;
    use shared_types::remote_protocol::{
        JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGitExit, RemoteGrantId,
        RemoteIncarnationId, RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure,
        RpcFailureCode,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const RETAINED_OUTPUT_BYTES: usize = 64 * 1024;
    const HOOK_OUTPUT_BYTES: usize = RETAINED_OUTPUT_BYTES + 1;
    const HOOK_STREAMS: usize = 2;
    const TAG: &str = "flooded-tag";
    const STDERR_TRUNCATION_MARKER: &str = "[git stderr truncated: bytes omitted]";

    let fixture = common::repository();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight(TAG, &commit, false).unwrap();
    let hook = fixture.repo.path().join("hooks/reference-transaction");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nif [ \"$1\" = prepared ]; then\n  head -c {HOOK_OUTPUT_BYTES} /dev/zero | tr '\\000' x\n  head -c {HOOK_OUTPUT_BYTES} /dev/zero | tr '\\000' x >&2\n  exit 1\nfi\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let stock =
        Command::new("git").args(["tag", "-d", TAG]).current_dir(&fixture.path).output().unwrap();
    let git_exit_code = u8::try_from(stock.status.code().unwrap()).unwrap();
    assert_ne!(git_exit_code, 0);
    assert!(stock.stdout.is_empty());
    assert!(stock.stderr.len() > HOOK_STREAMS * HOOK_OUTPUT_BYTES);
    let retained_stderr =
        String::from_utf8(stock.stderr[..RETAINED_OUTPUT_BYTES].to_vec()).unwrap();
    assert!(retained_stderr.bytes().all(|byte| byte == b'x'));
    let response = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::GitExit,
            message: ProtocolText::try_from("Git command failed".to_owned()).unwrap(),
            data: None,
            git_exit: Some(RemoteGitExit {
                exit_code: git_exit_code,
                stdout: String::new(),
                stderr: retained_stderr.clone(),
                stdout_truncated: false,
                stderr_truncated: true,
            }),
            typed: None,
        },
    };
    let failure = Failure::from_rpc(response);
    assert_eq!(failure.exit_code(), git_exit_code);
    let (stdout, stderr) = failure.git_output().unwrap();
    assert_eq!(stdout, "");
    assert_eq!(stderr, format!("{retained_stderr}\n{STDERR_TRUNCATION_MARKER}\n"));
}

#[cfg(unix)]
#[test]
fn remote_git_exit_marks_stdout_omitted_after_prefix() {
    use gitvane_cli::reply::Failure;
    use shared_types::remote_protocol::{
        JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGitExit, RemoteGrantId,
        RemoteIncarnationId, RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure,
        RpcFailureCode,
    };
    use std::process::Command;

    const RETAINED_OUTPUT_BYTES: usize = 64 * 1024;
    const RESOLVED_REVISION: &str = "HEAD";
    const MISSING_REVISION: &str = "missing-revision";
    const STDOUT_TRUNCATION_MARKER: &str = "[git stdout truncated: bytes omitted]";

    let fixture = common::repository();
    let resolved_line = format!("{}\n", fixture.head);
    let revisions = RETAINED_OUTPUT_BYTES / resolved_line.len() + 1;
    let stock = Command::new("git")
        .arg("rev-parse")
        .args(std::iter::repeat_n(RESOLVED_REVISION, revisions))
        .arg(MISSING_REVISION)
        .current_dir(&fixture.path)
        .output()
        .unwrap();
    let git_exit_code = u8::try_from(stock.status.code().unwrap()).unwrap();
    assert_ne!(git_exit_code, 0);
    assert!(stock.stdout.len() > RETAINED_OUTPUT_BYTES);
    assert!(!stock.stderr.is_empty());
    assert!(stock.stderr.len() <= RETAINED_OUTPUT_BYTES);
    let retained_stdout =
        String::from_utf8(stock.stdout[..RETAINED_OUTPUT_BYTES].to_vec()).unwrap();
    assert!(resolved_line.repeat(revisions).starts_with(&retained_stdout));
    let stock_stderr = String::from_utf8(stock.stderr).unwrap();
    let response = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::GitExit,
            message: ProtocolText::try_from("Git command failed".to_owned()).unwrap(),
            data: None,
            git_exit: Some(RemoteGitExit {
                exit_code: git_exit_code,
                stdout: retained_stdout.clone(),
                stderr: stock_stderr.clone(),
                stdout_truncated: true,
                stderr_truncated: false,
            }),
            typed: None,
        },
    };
    let failure = Failure::from_rpc(response);
    assert_eq!(failure.exit_code(), git_exit_code);
    let (stdout, stderr) = failure.git_output().unwrap();
    assert_eq!(stdout, format!("{retained_stdout}\n{STDOUT_TRUNCATION_MARKER}\n"));
    assert_eq!(stderr, stock_stderr);
}
