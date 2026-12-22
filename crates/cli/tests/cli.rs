#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use crate::common;

use common::{assert_failure, gv, json_in};
use gitvane_cli::GlobalArgs;
use gitvane_cli::commands::insights::InsightsKind;
use gitvane_cli::commands::insights::{self, InsightsCommand};
use gitvane_cli::commands::preview;
use gitvane_cli::reply::Failure;
use serde_json::{Value, json};
use shared_types::preview::{
    PreviewAdapterSnapshot, PreviewAdapterStatus, PreviewFileMapping, PreviewFileMappingStatus,
    PreviewIdentity, PreviewMappingEvidence, PreviewMappingOutcome, PreviewMappingSession,
    PreviewMappingSessionResult, PreviewPhase, PreviewRenderedInstance, PreviewSourceLocation,
};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command as ProcessCommand;

const PREVIEW_TEST_REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PREVIEW_TEST_PROVIDER: &str = "provider:preview";
const PREVIEW_TEST_PULL_REQUEST: &str = "pull:preview";
const PREVIEW_TEST_GENERATION: i64 = 1;

fn preview_json(repository: &Path, data_dir: &Path) -> Value {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .arg("preview")
        .arg("mapping")
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .expect("preview CLI output");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).expect("preview JSON")
}

fn seed_preview_session(
    repository: &Path,
    data_dir: &Path,
    phase: PreviewPhase,
    worktree: Option<&Path>,
) -> (store::SqlStore, PreviewIdentity) {
    seed_preview_session_named(repository, data_dir, phase, worktree, PREVIEW_TEST_PULL_REQUEST)
}

fn seed_preview_session_named(
    repository: &Path,
    data_dir: &Path,
    phase: PreviewPhase,
    worktree: Option<&Path>,
    pull_request_id: &str,
) -> (store::SqlStore, PreviewIdentity) {
    let store = store::open_peer_sql_store(data_dir).expect("preview store");
    let common = git_engine::repository_identity(repository.to_str().expect("repository path"))
        .expect("repository common path");
    let repository_identity =
        shared_types::RepositoryIdentity::from_directory(&common).expect("repository identity");
    let identity = PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: PREVIEW_TEST_PROVIDER.to_owned(),
        pull_request_id: pull_request_id.to_owned(),
        revision: PREVIEW_TEST_REVISION.to_owned(),
    };
    {
        use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, PREVIEW_SESSIONS, RecordKey, WriteSet};
        let active = matches!(phase, PreviewPhase::Running | PreviewPhase::Ready);
        let stored = serde_json::from_value(json!({
            "identity": identity,
            "generation": PREVIEW_TEST_GENERATION,
            "phase": phase,
            "connection": if active { "connected" } else { "disconnected" },
            "cleanup_error": false,
            "logs": [],
            "dropped_log_bytes": 0,
            "stop_requested": false,
            "workspace": worktree.map(|path| {
                let path = path.to_str().expect("worktree path");
                json!({"common_path": path, "name": path, "path": path})
            }),
        }))
        .expect("stored session");
        let key = RecordKey::new()
            .text(&identity.repository_identity)
            .text(&identity.provider_repository_id)
            .text(&identity.pull_request_id)
            .text(&identity.revision);
        let engine =
            Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS).expect("fixture engine");
        let mut writes = WriteSet::new();
        writes.put(&PREVIEW_SESSIONS, &key, &stored).expect("fixture session");
        engine.submit(writes).expect("submit fixture").wait().expect("commit fixture");
        engine.close().expect("close fixture engine");
    }
    (store, identity)
}

#[test]
fn preview_mapping_text_escapes_control_characters_even_for_untrusted_snapshots() {
    let path = "src/real.tsx\nforged  Mapped  1";
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: PREVIEW_TEST_PROVIDER.to_owned(),
        pull_request_id: PREVIEW_TEST_PULL_REQUEST.to_owned(),
        revision: PREVIEW_TEST_REVISION.to_owned(),
    };
    let outcome = PreviewMappingOutcome::Available(vec![PreviewMappingSession {
        identity,
        generation: PREVIEW_TEST_GENERATION as u64,
        result: PreviewMappingSessionResult::Available {
            adapter_status: PreviewAdapterStatus::Available,
            files: vec![PreviewFileMapping {
                path: path.to_owned(),
                status: PreviewFileMappingStatus::Mapped,
                rendered_instances: 1,
            }],
        },
    }]);
    let output = preview::output(outcome).expect("preview mapping output");
    assert_eq!(output.text.lines().count(), 1);
    assert!(output.text.contains("src/real.tsx\\nforged"));
    assert_eq!(output.result["value"][0]["result"]["value"]["files"][0]["path"], path);
}

#[test]
fn preview_mapping_reports_each_changed_file_state_and_instance_count() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Available,
        adapter_name: Some("react".to_owned()),
        adapter_version: Some("1".to_owned()),
        build_mode: None,
        capabilities: Vec::new(),
        instances: ["first", "second"]
            .into_iter()
            .map(|instance_id| PreviewRenderedInstance {
                instance_id: instance_id.to_owned(),
                source: PreviewSourceLocation {
                    path: "src/App.tsx".to_owned(),
                    line: 1,
                    column: 1,
                    evidence: PreviewMappingEvidence::RuntimeComponent,
                },
                root_id: None,
            })
            .collect(),
        route_candidates: Vec::new(),
    };
    let paths = vec![
        "src/App.tsx".to_owned(),
        "src/Empty.jsx".to_owned(),
        "src/Other.vue".to_owned(),
        "README.md".to_owned(),
    ];
    let published = workspace_runtime::preview_mapping::publish(
        &store,
        identity,
        PREVIEW_TEST_GENERATION as u64,
        String::new(),
        adapter,
        Some(paths),
    )
    .expect("publish preview mapping");
    assert!(published);
    let result = preview_json(&fixture.path, &data_dir);
    let files =
        result["result"]["value"][0]["result"]["value"]["files"].as_array().expect("mapped files");
    assert!(!files.is_empty());
    assert_eq!(files.len(), 4);
    assert_eq!(
        files[0],
        json!({"path": "README.md", "status": "unsupported", "renderedInstances": 0})
    );
    assert_eq!(
        files[1],
        json!({"path": "src/App.tsx", "status": "mapped", "renderedInstances": 2})
    );
    assert_eq!(
        files[2],
        json!({"path": "src/Empty.jsx", "status": "unmapped", "renderedInstances": 0})
    );
    assert_eq!(
        files[3],
        json!({"path": "src/Other.vue", "status": "unsupported", "renderedInstances": 0})
    );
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
fn every_insight_reports_typed_unavailable_for_missing_non_repository_and_vanished_paths() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let vanished = common::repository();
    drop(vanished.repo);
    std::fs::remove_dir_all(&vanished.path).expect("remove repository checkout");

    let commands: &[(&[&str], &str, &str, &str)] = &[
        (&["insights", "messages"], "insights.messages", "availability", "unavailable"),
        (&["insights", "size"], "insights.size", "status", "unavailable"),
        (&["insights", "hotspots", "--since", "0"], "insights.hotspots", "state", "unavailable"),
        (&["insights", "coupling", common::TRACKED], "insights.coupling", "status", "unavailable"),
    ];
    let paths = [
        ("missing", missing.as_path()),
        ("non-repository", directory.path()),
        ("vanished worktree", vanished.path.as_path()),
    ];
    assert!(!commands.is_empty());
    assert!(!paths.is_empty());

    for (path_kind, path) in paths {
        for (arguments, command, state_field, unavailable) in commands {
            let (exit, reply) = json_in(path, arguments.iter().copied());
            assert_eq!(exit, 0, "{path_kind}: {command}: {reply}");
            assert_eq!(reply["status"], "success", "{path_kind}: {command}: {reply}");
            assert_eq!(reply["command"], *command, "{path_kind}: {command}: {reply}");
            assert_eq!(
                reply["result"][*state_field], *unavailable,
                "{path_kind}: {command}: {reply}"
            );
            match *command {
                "insights.messages" => {
                    assert_eq!(reply["result"]["unavailableReason"], "repository")
                }
                "insights.size" => assert_eq!(reply["result"]["data"]["reason"], "repository"),
                "insights.coupling" => assert_eq!(reply["result"]["reason"], "repository"),
                "insights.hotspots" => {
                    assert!(!reply["result"]["reason"].as_str().expect("reason").is_empty())
                }
                _ => panic!("unexpected insight command"),
            }
        }
    }
}

#[test]
fn gv_insights_preserve_loss_and_refusal_across_commands() {
    use shared_errors::ErrorClass;
    let cases = [
        ("repository_path_unavailable", ErrorClass::NotFound, false),
        ("repository_not_found", ErrorClass::NotFound, false),
        ("remote_peer_closed", ErrorClass::Transport, true),
    ];
    assert_eq!(cases.len(), 3);
    let global = GlobalArgs {
        remote: Some(Path::new("/run/gitvane").to_path_buf()),
        ..GlobalArgs::default()
    };
    for (code, class, remote) in cases {
        let failure = || gitvane_cli::Failure::Remote {
            code,
            class,
            message: "insight source unavailable".to_owned(),
        };
        let coupling = insights::present_coupling(Err(failure()), common::TRACKED)
            .expect("coupling unavailable");
        assert_eq!(coupling.result["status"], "unavailable");
        assert_eq!(coupling.result["reason"], if remote { "remoteSession" } else { "repository" });
        let hotspots =
            insights::unavailable_for(&InsightsCommand::Hotspots { since: Some(0) }, failure())
                .expect("hotspots unavailable");
        assert_eq!(hotspots.result["state"], "unavailable");
        let messages = insights::unavailable_open(failure(), &global, InsightsKind::Messages)
            .expect("message insight unavailable");
        assert_eq!(messages.result["availability"], "unavailable");
        let size = insights::unavailable_open(failure(), &global, InsightsKind::Size)
            .expect("history size unavailable");
        assert_eq!(size.result["status"], "unavailable");
        assert!(gitvane_cli::commands::agent::stats_loss(&failure()));
        let graph_kinds = [
            gitvane_cli::commands::graph::GraphInsightKind::DateMap,
            gitvane_cli::commands::graph::GraphInsightKind::DateSelection,
            gitvane_cli::commands::graph::GraphInsightKind::HeatRange,
        ];
        assert_eq!(graph_kinds.len(), 3);
        for kind in graph_kinds {
            let graph = gitvane_cli::commands::graph::unavailable_insight(kind, failure())
                .expect("graph insight unavailable");
            assert_eq!(graph.result["status"], "unavailable");
        }
    }
    let errors = [
        ("remote_transport", ErrorClass::Transport),
        ("remote_connect", ErrorClass::Transport),
        ("remote_protocol", ErrorClass::Transport),
        ("remote_request_capacity_busy", ErrorClass::Transport),
        ("worktree_not_a_working_tree", ErrorClass::NotFound),
    ];
    assert_eq!(errors.len(), 5);
    for (code, class) in errors {
        let failure = || gitvane_cli::Failure::Remote {
            code,
            class,
            message: "remote read failed".to_owned(),
        };
        assert!(insights::present_coupling(Err(failure()), common::TRACKED).is_err());
        assert!(
            insights::unavailable_for(&InsightsCommand::Hotspots { since: Some(0) }, failure())
                .is_err()
        );
        assert!(insights::unavailable_open(failure(), &global, InsightsKind::Messages).is_err());
        assert!(insights::unavailable_open(failure(), &global, InsightsKind::Size).is_err());
        assert!(!gitvane_cli::commands::agent::stats_loss(&failure()));
        for kind in [
            gitvane_cli::commands::graph::GraphInsightKind::DateMap,
            gitvane_cli::commands::graph::GraphInsightKind::DateSelection,
            gitvane_cli::commands::graph::GraphInsightKind::HeatRange,
        ] {
            assert!(gitvane_cli::commands::graph::unavailable_insight(kind, failure()).is_err());
        }
    }
    let refused = || gitvane_cli::Failure::Remote {
        code: "repository_not_in_session",
        class: ErrorClass::Refused,
        message: "scope refused".to_owned(),
    };
    assert!(insights::present_coupling(Err(refused()), common::TRACKED).is_err());
    assert!(
        insights::unavailable_for(&InsightsCommand::Hotspots { since: Some(0) }, refused())
            .is_err()
    );
    assert!(insights::unavailable_open(refused(), &global, InsightsKind::Messages).is_err());
    assert!(insights::unavailable_open(refused(), &global, InsightsKind::Size).is_err());
    assert!(!gitvane_cli::commands::agent::stats_loss(&refused()));
    for kind in [
        gitvane_cli::commands::graph::GraphInsightKind::DateMap,
        gitvane_cli::commands::graph::GraphInsightKind::DateSelection,
        gitvane_cli::commands::graph::GraphInsightKind::HeatRange,
    ] {
        assert!(gitvane_cli::commands::graph::unavailable_insight(kind, refused()).is_err());
    }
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
fn terminal_output_escapes_bidirectional_formatting_characters() {
    let raw = "before\u{202e}reversed\u{2066}isolated\u{2069}after";
    assert_eq!(
        gitvane_cli::output::terminal_safe(raw),
        "before\\u{202e}reversed\\u{2066}isolated\\u{2069}after"
    );
}

#[tokio::test]
async fn preview_export_preserves_existing_file_and_cli_approval_refuses_stale_proposal() {
    use shared_types::preview::{
        PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity,
        PreviewProposal, PreviewProposalLayer, PreviewReadiness,
    };
    use shared_types::repository_configuration::ConfigurationScope;

    let fixture = common::repository();
    let data = fixture.temp.path().join("app-data");
    let sql = store::open_peer_sql_store(&data).expect("store");
    let local_id = store::RecordId::generate().expect("local id");
    let account_id = store::RecordId::generate().expect("account id");
    let provider_id = store::RecordId::generate().expect("provider id");
    let pull_id = store::RecordId::generate().expect("pull id");
    let common = git_engine::repository_identity(fixture.path.to_str().expect("path"))
        .expect("common git directory");
    let local = store::RepositoryRecord {
        id: local_id,
        canonical_git_dir: store::LocalDirectoryPath::parse(common.to_str().expect("common path"))
            .expect("local path"),
        display_name: "fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "fixture".to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:fixture")
            .expect("credential"),
        login: Some("fixture".to_owned()),
    };
    let provider = store::ProviderRepositoryRecord {
        id: provider_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "42".to_owned(),
        display_name: "fixture".to_owned(),
        full_path: "fixture/repository".to_owned(),
    };
    sql.upsert_provider_account(account).await.expect("account");
    sql.seed_provider_repository(provider.clone()).await.expect("provider");
    sql.persist_repository_provider_link(local, provider, 1).await.expect("link");
    sql.upsert_pull_request(store::PullRequestRecord {
        id: pull_id.clone(),
        provider_repository_id: provider_id.clone(),
        remote_pull_request_id: "7".to_owned(),
        number: 7,
        title: "fixture preview".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(&fixture.head.to_string()).expect("head"),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    })
    .await
    .expect("pull request");
    let identity = PreviewIdentity {
        repository_identity: shared_types::RepositoryIdentity::from_directory(&common)
            .expect("identity")
            .as_str()
            .to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: fixture.head.to_string(),
    };
    let proposal = PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: ".".to_owned(),
        image: format!("sha256:{}", "a".repeat(64)),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: 3000, route: "/".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: false, interaction: false },
        requirements: Vec::new(),
    };
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    let reviewed_digest = proposal.digest().expect("reviewed digest");
    sql.put_preview_layers(identity.clone(), layers, proposal.clone(), None).expect("settings");
    drop(sql);

    let export = || {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .arg("--json")
            .args(["preview", "export", pull_id.as_str()])
            .env("GITVANE_DATA_DIR", &data)
            .output()
            .expect("gv export");
        assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
        (
            output.status.code().expect("exit code"),
            serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("JSON"),
        )
    };
    let (first_exit, first) = export();
    assert_eq!(first_exit, 0, "{first}");
    assert_eq!(first["command"], "preview.export");
    assert_eq!(first["result"]["kind"], "exported");
    let file = fixture.path.join(".gitvane/preview.yaml");
    let original = std::fs::read(&file).expect("configuration file");
    assert!(!original.is_empty());
    let (second_exit, second) = export();
    assert_eq!(second_exit, 0, "{second}");
    assert_eq!(second["result"]["kind"], "rejected");
    assert_eq!(second["result"]["value"], "exportExists");
    assert_eq!(std::fs::read(file).expect("unchanged configuration"), original);

    let sql = store::open_peer_sql_store(&data).expect("store");
    let mut changed = proposal;
    changed.start.args.push("changed".to_owned());
    let changed_layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: changed.clone(),
    }];
    sql.put_preview_layers(
        identity.clone(),
        changed_layers,
        changed.clone(),
        Some(reviewed_digest.clone()),
    )
    .expect("changed proposal");
    drop(sql);

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["preview", "config", "approve", pull_id.as_str(), &reviewed_digest])
        .env("GITVANE_DATA_DIR", &data)
        .output()
        .expect("gv approve");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_CONFLICT)));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(reply["code"], "preview_proposal_stale");
    let sql = store::open_peer_sql_store(&data).expect("store");
    let stored = sql.get_preview_settings(identity).expect("settings").expect("proposal");
    assert_eq!(stored.proposal, changed);
    assert!(stored.local_authorization.is_none());
    let current_identity = stored.identity.clone();
    let current_digest = stored.proposal_sha256;
    drop(sql);

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["preview", "config", "approve", pull_id.as_str(), &current_digest])
        .env("GITVANE_DATA_DIR", &data)
        .output()
        .expect("gv approve current proposal");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_SUCCESS)));
    let sql = store::open_peer_sql_store(&data).expect("store");
    let approved = sql.get_preview_settings(current_identity).expect("settings").expect("proposal");
    assert_eq!(
        approved.local_authorization.expect("authorization").proposal_sha256,
        current_digest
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
            "remote_session_unavailable",
            "unavailable",
            9,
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

#[test]
fn cleanup_failure_keeps_error_checkout_after_registration_disappears_or_rebinds() {
    use gitvane_cli::commands::branch::cleanup_failure_worktree_path;
    use shared_errors::Error;
    use workspace_runtime::branch_hygiene::BranchCleanupFailure;

    let fixture = common::repository();
    let original = fixture.temp.path().join("original-checkout").to_str().unwrap().to_owned();
    let mut registrations = git_engine::list_worktrees(fixture.path.to_str().unwrap()).unwrap();
    assert_eq!(registrations.len(), 1);
    registrations[0].branch_name = Some("failed-branch".to_owned());
    let errors = [
        Error::WorktreeRemoveIgnored { worktree_path: original.clone(), count: 11 },
        Error::WorktreeRemoveDirty { worktree_path: original.clone() },
        Error::WorktreeRemoveLocked { worktree_path: original.clone() },
        Error::WorktreeRemoveSymlink { worktree_path: original.clone() },
    ];
    for error in errors {
        let mut failed = BranchCleanupFailure {
            branch_name: "failed-branch".to_owned(),
            worktree_path: Some("stale-prepared-checkout".to_owned()),
            error: Failure::Settlement {
                primary: Box::new(Failure::Local(error)),
                cleanup: Box::new(Error::RemotePeerClosed),
            },
        };
        assert_eq!(
            cleanup_failure_worktree_path(&failed, Some(&registrations)),
            Some(original.clone())
        );
        assert_eq!(cleanup_failure_worktree_path(&failed, Some(&[])), Some(original.clone()));
        assert_eq!(cleanup_failure_worktree_path(&failed, None), Some(original.clone()));
        failed.worktree_path = None;
        let mut rebound = registrations.clone();
        rebound[0].path = original.clone();
        rebound[0].branch_name = Some("different-branch".to_owned());
        assert_eq!(cleanup_failure_worktree_path(&failed, Some(&rebound)), Some(original.clone()));
        assert_eq!(cleanup_failure_worktree_path(&failed, Some(&[])), Some(original.clone()));
    }
    let unknown = BranchCleanupFailure {
        branch_name: "unknown-branch".to_owned(),
        worktree_path: None,
        error: Failure::Local(Error::RemotePeerClosed),
    };
    assert_eq!(cleanup_failure_worktree_path(&unknown, Some(&registrations)), None);
}
