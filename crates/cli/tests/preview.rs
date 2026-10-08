use crate::common;

use serde_json::{Value, json};
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity,
    PreviewLocalAuthorization, PreviewProposal, PreviewProposalLayer, PreviewReadiness,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PORT: u16 = 3000;

fn identity(repository: &Path, revision: &str) -> PreviewIdentity {
    let common = git_engine::repository_identity(repository.to_str().expect("repository path"))
        .expect("git directory");
    PreviewIdentity {
        repository_identity: RepositoryIdentity::from_directory(&common)
            .expect("repository identity")
            .as_str()
            .to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "request".to_owned(),
        revision: revision.to_owned(),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: ".".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["start".to_owned()] },
        readiness: PreviewReadiness { port: PORT, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: false, interaction: false },
        requirements: Vec::new(),
    }
}

fn run(data: &Path, repository: &Path, args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .arg("preview")
        .args(args)
        .output()
        .expect("gv preview");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("exit code"),
        serde_json::from_slice(&output.stdout).expect("JSON"),
    )
}

fn encoded(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("JSON argument")
}

#[test]
fn preview_config_show_propose_and_authorize_use_ipc_outcomes() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let identity = identity(&fixture.path, &fixture.head.to_string());
    let identity_json = encoded(&identity);
    let (code, missing) = run(data.path(), &fixture.path, &["config", "show", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(missing["result"], json!({"kind":"unavailable","value":"configuration"}));

    let proposal = proposal();
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    let context = ResolutionContext::default();
    let (code, saved) = run(
        data.path(),
        &fixture.path,
        &["config", "propose", &identity_json, &encoded(&layers), &encoded(&context)],
    );
    assert_eq!(code, 0, "{saved}");
    assert_eq!(saved["command"], "preview.config.propose");
    assert!(saved["result"].is_null());

    let (code, shown) = run(data.path(), &fixture.path, &["config", "show", &identity_json]);
    assert_eq!(code, 0, "{shown}");
    assert_eq!(shown["result"]["kind"], "settings");
    assert_eq!(shown["result"]["value"]["proposal"], json!(proposal));

    let authorization = PreviewLocalAuthorization {
        proposal_sha256: proposal.digest().expect("digest"),
        secret_refs: Vec::new(),
        allowed_requirements: Vec::new(),
    };
    let (code, authorized) = run(
        data.path(),
        &fixture.path,
        &["config", "authorize", &identity_json, &encoded(&authorization)],
    );
    assert_eq!(code, 0, "{authorized}");
    assert_eq!(authorized["command"], "preview.config.authorize");
    assert!(authorized["result"].is_null());
    let (code, shown) = run(data.path(), &fixture.path, &["config", "show", &identity_json]);
    assert_eq!(code, 0, "{shown}");
    assert_eq!(shown["result"]["value"]["localAuthorization"], json!(authorization));
}

#[test]
fn preview_start_status_stop_and_logs_refuse_unowned_sessions_with_typed_outcomes() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let identity_json = encoded(&identity(&fixture.path, &fixture.head.to_string()));
    let (code, start) = run(data.path(), &fixture.path, &["start", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(start["result"], json!({"kind":"unavailable","value":"repository"}));
    let (code, status) = run(data.path(), &fixture.path, &["status", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(status["result"], json!({"kind":"unavailable","value":"session"}));
    let (code, stop) = run(data.path(), &fixture.path, &["stop", &identity_json, "1"]);
    assert_ne!(code, 0);
    assert_eq!(stop["result"], json!({"kind":"unavailable","value":"workspace"}));
    let (code, logs) = run(data.path(), &fixture.path, &["logs", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(logs["result"], json!({"kind":"unavailable","value":"session"}));
}

#[test]
fn missing_repository_refuses_every_preview_verb_without_creating_store() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let missing = data.path().join("missing");
    let identity_json = encoded(&identity(&fixture.path, &fixture.head.to_string()));
    let layers = encoded(&vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal(),
    }]);
    let context = encoded(&ResolutionContext::default());
    let authorization = encoded(&PreviewLocalAuthorization {
        proposal_sha256: proposal().digest().expect("digest"),
        secret_refs: Vec::new(),
        allowed_requirements: Vec::new(),
    });
    let commands: [&[&str]; 7] = [
        &["config", "show", &identity_json],
        &["config", "propose", &identity_json, &layers, &context],
        &["config", "authorize", &identity_json, &authorization],
        &["start", &identity_json],
        &["status", &identity_json],
        &["stop", &identity_json, "1"],
        &["logs", &identity_json],
    ];
    assert!(commands.len() > 0);
    for command in commands {
        let (code, reply) = run(data.path(), &missing, command);
        assert_ne!(code, 0, "{reply}");
        assert_eq!(reply["result"], json!({"kind":"unavailable","value":"repository"}));
    }
}

#[test]
fn mcp_advertises_preview_verbs_and_returns_typed_unavailable_status() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data.path())
        .arg("--repo")
        .arg(&fixture.path)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("mcp");
    let mut input = child.stdin.take().expect("mcp input");
    let mut output = BufReader::new(child.stdout.take().expect("mcp output"));
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .expect("list request");
    input.flush().expect("flush list");
    let mut line = String::new();
    output.read_line(&mut line).expect("list response");
    let listed: Value = serde_json::from_str(&line).expect("list JSON");
    let tools = listed["result"]["tools"].as_array().expect("tools");
    assert!(!tools.is_empty());
    let names = tools.iter().filter_map(|tool| tool["name"].as_str()).collect::<Vec<_>>();
    assert!(names.len() > 0);
    for name in [
        "preview.config.show",
        "preview.config.propose",
        "preview.config.authorize",
        "preview.start",
        "preview.status",
        "preview.stop",
        "preview.logs",
    ] {
        assert!(names.contains(&name), "missing {name}");
    }
    line.clear();
    writeln!(
        input,
        "{}",
        json!({
            "jsonrpc":"2.0",
            "id":2,
            "method":"tools/call",
            "params":{
                "name":"preview.status",
                "arguments":{"identity":encoded(&identity(&fixture.path, &fixture.head.to_string()))}
            }
        })
    )
    .expect("status request");
    input.flush().expect("flush status");
    output.read_line(&mut line).expect("status response");
    let status: Value = serde_json::from_str(&line).expect("status JSON");
    assert_eq!(status["result"]["isError"], true);
    assert_eq!(
        status["result"]["structuredContent"]["result"],
        json!({"kind":"unavailable","value":"session"})
    );
    drop(input);
    child.wait().expect("mcp exit");
}
