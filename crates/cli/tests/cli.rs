use crate::common;

use clap::{Parser, error::ErrorKind};
use common::{assert_failure, gv};
use gitvane_cli::commands::worktree::WorktreeCommand;
use gitvane_cli::{Cli, Command, GlobalArgs};
use std::ffi::OsString;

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
fn preview_sources_reads_the_shared_manifest_and_reports_missing_revision_as_unavailable() {
    let revision = tempfile::tempdir().unwrap();
    std::fs::create_dir(revision.path().join("src")).unwrap();
    std::fs::write(revision.path().join("src/Counter.jsx"), "component").unwrap();
    let root = revision.path().to_str().unwrap();
    let valid =
        common::gv(["--json", "preview", "sources", root, "--changed-path", "src/Counter.jsx"]);
    assert!(valid.status.success());
    let ready: serde_json::Value = serde_json::from_slice(&valid.stdout).unwrap();
    common::assert_success(&ready, "preview.sources", "preview.sources");
    assert_eq!(ready["result"]["status"], "ready");
    let paths = ready["result"]["sourcePaths"].as_array().unwrap();
    assert!(!paths.is_empty());
    assert_eq!(ready["result"]["sourcePaths"], serde_json::json!(["src/Counter.jsx"]));

    let missing = revision.path().join("missing");
    let missing = common::gv([
        "--json",
        "preview",
        "sources",
        missing.to_str().unwrap(),
        "--changed-path",
        "src/Counter.jsx",
    ]);
    assert!(missing.status.success());
    let unavailable: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    common::assert_success(&unavailable, "preview.sources", "preview.sources");
    assert_eq!(unavailable["result"]["status"], "unavailable");
    assert_eq!(unavailable["result"]["sourcePaths"], serde_json::json!([]));

    let foreign = common::gv([
        "--json",
        "preview",
        "sources",
        root,
        "--changed-path",
        "../other-project/src/Counter.jsx",
    ]);
    assert!(foreign.status.success());
    let rejected: serde_json::Value = serde_json::from_slice(&foreign.stdout).unwrap();
    common::assert_success(&rejected, "preview.sources", "preview.sources");
    assert_eq!(rejected["result"]["status"], "unavailable");
    assert_eq!(rejected["result"]["sourcePaths"], serde_json::json!([]));

    let remote = common::gv([
        "--json",
        "--remote",
        "/missing",
        "--grant",
        "review",
        "preview",
        "sources",
        root,
        "--changed-path",
        "src/Counter.jsx",
    ]);
    assert!(remote.status.success());
    let remote_unavailable: serde_json::Value = serde_json::from_slice(&remote.stdout).unwrap();
    common::assert_success(&remote_unavailable, "preview.sources", "preview.sources");
    assert_eq!(remote_unavailable["result"]["status"], "unavailable");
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
            "validation",
            "invalid_input",
            2,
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
