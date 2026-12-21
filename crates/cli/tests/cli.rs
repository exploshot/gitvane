use crate::common;

use clap::{Parser, error::ErrorKind};
use common::{assert_failure, gv, gv_in, json_in};
use gitvane_cli::commands;
use gitvane_cli::commands::insights::InsightsKind;
use gitvane_cli::commands::insights::{self, InsightsCommand};
use gitvane_cli::commands::preview;
use gitvane_cli::commands::worktree::WorktreeCommand;
use gitvane_cli::reply::Failure;
use gitvane_cli::{Cli, Command, GlobalArgs, target};
use serde_json::{Value, json};
use shared_types::preview::{
    PreviewAdapterSnapshot, PreviewAdapterStatus, PreviewFileMapping, PreviewFileMappingStatus,
    PreviewIdentity, PreviewMappingEvidence, PreviewMappingOutcome, PreviewMappingSession,
    PreviewMappingSessionResult, PreviewMappingUnavailable, PreviewPhase, PreviewRenderedInstance,
    PreviewSourceLocation,
};
use std::ffi::OsString;
use std::io::ErrorKind as IoErrorKind;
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
    store
        .seed_preview_session(
            identity.clone(),
            phase,
            worktree.map(|path| path.to_str().expect("worktree path").to_owned()),
        )
        .expect("seed preview session");
    (store, identity)
}

#[test]
fn preview_mapping_missing_repository_is_typed_unavailable() {
    let directory = tempfile::tempdir().expect("preview directory");
    let result = preview_json(&directory.path().join("missing"), directory.path());
    assert_eq!(result["result"], json!({"kind": "unavailable", "value": "repository"}));
}

#[test]
fn preview_mapping_open_failure_keeps_initialization_and_remote_authorization_distinct() {
    let initialization = Failure::Local(shared_errors::Error::Store {
        operation: "open_preview_store",
        table: "preview".to_owned(),
        detail: "unavailable".to_owned(),
    });
    assert_eq!(
        preview::open_unavailable(initialization, false).expect("storage initialization"),
        PreviewMappingUnavailable::Initialization
    );
    let authorization = Failure::Local(shared_errors::Error::Authentication {
        host: "GitVane daemon".to_owned(),
        username: None,
    });
    assert_eq!(
        preview::open_unavailable(authorization, true).expect("remote authorization"),
        PreviewMappingUnavailable::RemoteAuthorization
    );
    let session = Failure::Local(shared_errors::Error::RemotePeerClosed);
    assert_eq!(
        preview::open_unavailable(session, true).expect("remote session"),
        PreviewMappingUnavailable::RemoteSession
    );
}

#[test]
fn preview_mapping_open_validation_failure_keeps_its_typed_error() {
    let runtime = tempfile::tempdir().expect("remote directory");
    std::fs::write(runtime.path().join("token"), b"short").expect("invalid token");
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime.path())
        .args(["--grant", "repository", "preview", "mapping", "--json"])
        .output()
        .expect("remote preview output");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let reply: Value = serde_json::from_slice(&output.stdout).expect("remote preview JSON");
    assert_eq!(reply["code"], "validation");
    assert_eq!(reply["class"], "invalid_input");
    assert!(reply["message"].as_str().expect("validation message").contains("32 bytes"));
}

#[test]
fn preview_mapping_remote_lifecycle_failures_are_typed_unavailable() {
    let grant = shared_errors::Error::RepositoryNotInSession { path: None };
    let session = shared_errors::Error::RemoteSessionUnavailable;
    let repository = shared_errors::Error::RepositoryPathUnavailable {
        path: std::path::PathBuf::from("missing"),
    };
    let missing_repository =
        shared_errors::Error::RepositoryNotFound { path: std::path::PathBuf::from("missing") };
    let unrelated = shared_errors::Error::Validation { reason: "bad request".to_owned() };
    assert_eq!(
        target::preview_mapping_unavailable(&Failure::from(&grant)),
        Some(PreviewMappingUnavailable::RemoteAuthorization)
    );
    assert_eq!(
        target::preview_mapping_unavailable(&Failure::from(&session)),
        Some(PreviewMappingUnavailable::RemoteSession)
    );
    assert_eq!(
        target::preview_mapping_unavailable(&Failure::from(&repository)),
        Some(PreviewMappingUnavailable::Repository)
    );
    assert_eq!(
        target::preview_mapping_unavailable(&Failure::from(&missing_repository)),
        Some(PreviewMappingUnavailable::Repository)
    );
    assert_eq!(target::preview_mapping_unavailable(&Failure::from(&unrelated)), None);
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
fn preview_mapping_missing_worktree_is_typed_unavailable() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let missing = fixture.temp.path().join("missing-worktree");
    let (_store, _identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&missing));
    let result = preview_json(&fixture.path, &data_dir);
    assert_eq!(result["result"], json!({"kind": "unavailable", "value": "worktree"}));
}

#[test]
fn preview_mapping_stopped_preview_is_typed_unavailable() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Absent,
        adapter_name: None,
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    };
    assert!(
        workspace_runtime::preview_mapping::publish(
            &store,
            identity.clone(),
            PREVIEW_TEST_GENERATION as u64,
            String::new(),
            adapter,
            Some(vec!["src/App.tsx".to_owned()]),
        )
        .expect("publish prior mapping")
    );
    store
        .advance_preview_session(
            identity.clone(),
            PREVIEW_TEST_GENERATION as u64,
            shared_types::preview::PreviewPhase::Stopping,
            None,
            None,
            false,
        )
        .expect("stop preview");
    store
        .advance_preview_session(
            identity,
            PREVIEW_TEST_GENERATION as u64,
            shared_types::preview::PreviewPhase::Stopped,
            None,
            None,
            false,
        )
        .expect("stopped preview");
    let result = preview_json(&fixture.path, &data_dir);
    assert_eq!(result["result"], json!({"kind": "unavailable", "value": "stoppedPreview"}));
}

#[test]
fn preview_mapping_missing_remote_session_is_typed_unavailable() {
    let directory = tempfile::tempdir().expect("remote directory");
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(directory.path().join("missing-runtime"))
        .arg("--grant")
        .arg("repository")
        .arg("preview")
        .arg("mapping")
        .arg("--json")
        .output()
        .expect("remote preview output");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).expect("remote preview JSON");
    assert_eq!(result["result"], json!({"kind": "unavailable", "value": "remoteSession"}));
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
fn preview_mapping_reports_unavailable_files_when_adapter_is_absent() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Absent,
        adapter_name: None,
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    };
    assert!(
        workspace_runtime::preview_mapping::publish(
            &store,
            identity,
            PREVIEW_TEST_GENERATION as u64,
            String::new(),
            adapter,
            Some(vec!["src/App.tsx".to_owned()])
        )
        .expect("publish absent adapter")
    );
    let result = preview_json(&fixture.path, &data_dir);
    let files =
        result["result"]["value"][0]["result"]["value"]["files"].as_array().expect("changed files");
    assert!(!files.is_empty());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["status"], "unavailable");
}

#[test]
fn preview_mapping_resolves_project_relative_svelte_sources() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Available,
        adapter_name: Some("svelte".to_owned()),
        adapter_version: Some("1".to_owned()),
        build_mode: None,
        capabilities: Vec::new(),
        instances: vec![PreviewRenderedInstance {
            instance_id: "item".to_owned(),
            source: PreviewSourceLocation {
                path: "src/Item.svelte".to_owned(),
                line: 1,
                column: 1,
                evidence: PreviewMappingEvidence::CompilerSourceMap,
            },
            root_id: None,
        }],
        route_candidates: Vec::new(),
    };
    assert!(
        workspace_runtime::preview_mapping::publish(
            &store,
            identity,
            PREVIEW_TEST_GENERATION as u64,
            "web/".to_owned(),
            adapter,
            Some(vec!["web/src/Item.svelte".to_owned(), "src/Item.svelte".to_owned()]),
        )
        .expect("publish Svelte mapping")
    );
    let result = preview_json(&fixture.path, &data_dir);
    let files =
        result["result"]["value"][0]["result"]["value"]["files"].as_array().expect("Svelte files");
    assert!(!files.is_empty());
    assert_eq!(files.len(), 2);
    assert_eq!(
        files[0],
        json!({"path": "src/Item.svelte", "status": "unmapped", "renderedInstances": 0})
    );
    assert_eq!(
        files[1],
        json!({"path": "web/src/Item.svelte", "status": "mapped", "renderedInstances": 1})
    );
}

#[test]
fn preview_mapping_closed_webview_clears_the_running_session_snapshot() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Available,
        adapter_name: Some("react".to_owned()),
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    };
    assert!(
        workspace_runtime::preview_mapping::publish(
            &store,
            identity.clone(),
            PREVIEW_TEST_GENERATION as u64,
            String::new(),
            adapter,
            Some(vec!["src/App.tsx".to_owned()]),
        )
        .expect("publish mapping")
    );
    assert_eq!(preview_json(&fixture.path, &data_dir)["result"]["kind"], "available");
    workspace_runtime::preview_mapping::invalidate(
        &store,
        identity.clone(),
        PREVIEW_TEST_GENERATION as u64,
    )
    .expect("close webview mapping");
    let mappings =
        store.read_preview_mapping(identity.repository_identity.clone()).expect("mapping state");
    assert_eq!(mappings.len(), 1);
    assert!(mappings[0].adapter.is_none());
    let session =
        store.get_preview_session(identity).expect("preview session").expect("running preview");
    assert_eq!(session.phase, shared_types::preview::PreviewPhase::Running);
    drop(store);
    assert_eq!(
        preview_json(&fixture.path, &data_dir)["result"],
        json!({"kind": "unavailable", "value": "session"})
    );
}

#[test]
fn preview_mapping_accepts_changed_paths_with_spaces_and_unicode() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let paths = vec!["src/Hello World.tsx".to_owned(), "src/Überblick.tsx".to_owned()];
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Available,
        adapter_name: Some("react".to_owned()),
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: paths
            .iter()
            .enumerate()
            .map(|(index, path)| PreviewRenderedInstance {
                instance_id: format!("instance-{index}"),
                source: PreviewSourceLocation {
                    path: path.clone(),
                    line: 1,
                    column: 1,
                    evidence: PreviewMappingEvidence::RuntimeComponent,
                },
                root_id: None,
            })
            .collect(),
        route_candidates: Vec::new(),
    };
    assert!(
        workspace_runtime::preview_mapping::publish(
            &store,
            identity.clone(),
            PREVIEW_TEST_GENERATION as u64,
            String::new(),
            adapter.clone(),
            Some(paths),
        )
        .expect("publish unicode paths")
    );
    let result = preview_json(&fixture.path, &data_dir);
    let files =
        result["result"]["value"][0]["result"]["value"]["files"].as_array().expect("changed files");
    assert!(files.len() >= 2);
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["status"], "mapped");
    assert_eq!(files[1]["status"], "mapped");
    let invalid = [
        "../escape.tsx",
        "/absolute.tsx",
        "src/\0hidden.tsx",
        "src/real.tsx\nforged  Mapped  1",
        "src/real.tsx\rforged.tsx",
        "src/real.tsx\tforged.tsx",
    ];
    let expected = invalid.len();
    let mut rejected = 0;
    for path in invalid {
        assert!(
            workspace_runtime::preview_mapping::publish(
                &store,
                identity.clone(),
                PREVIEW_TEST_GENERATION as u64,
                String::new(),
                adapter.clone(),
                Some(vec![path.to_owned()]),
            )
            .is_err(),
            "accepted {path:?}"
        );
        rejected += 1;
    }
    assert!(rejected >= 1);
    assert_eq!(rejected, expected);
}

#[test]
fn preview_mapping_reports_unpublished_session_without_hiding_published_session() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("preview-data");
    let (store, identity) =
        seed_preview_session(&fixture.path, &data_dir, PreviewPhase::Running, Some(&fixture.path));
    let (_, unpublished) = seed_preview_session_named(
        &fixture.path,
        &data_dir,
        PreviewPhase::Running,
        Some(&fixture.path),
        "pull:unpublished",
    );
    let adapter = PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Available,
        adapter_name: Some("react".to_owned()),
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    };
    assert!(
        workspace_runtime::preview_mapping::publish(
            &store,
            identity.clone(),
            PREVIEW_TEST_GENERATION as u64,
            String::new(),
            adapter,
            Some(vec!["src/App.tsx".to_owned()]),
        )
        .expect("publish first session")
    );
    let result = preview_json(&fixture.path, &data_dir);
    assert_eq!(result["result"]["kind"], "available");
    let sessions = result["result"]["value"].as_array().expect("session results");
    assert!(sessions.len() >= 2);
    assert_eq!(sessions.len(), 2);
    let published = sessions
        .iter()
        .find(|session| {
            session["identity"]["pullRequestId"].as_str() == Some(identity.pull_request_id.as_str())
        })
        .expect("published session");
    let missing = sessions
        .iter()
        .find(|session| {
            session["identity"]["pullRequestId"].as_str()
                == Some(unpublished.pull_request_id.as_str())
        })
        .expect("unpublished session");
    assert_eq!(published["result"]["kind"], "available");
    assert_eq!(published["result"]["value"]["files"][0]["path"], "src/App.tsx");
    assert_eq!(missing["result"], json!({"kind": "unavailable", "value": "session"}));
    let human = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("preview")
        .arg("mapping")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .expect("human preview output");
    assert_eq!(human.status.code(), Some(0));
    let text = String::from_utf8(human.stdout).expect("human preview text");
    assert!(text.contains("src/App.tsx"));
    assert!(text.contains("pull:unpublished preview mapping unavailable"));
}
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
    assert_eq!(reply["result"]["reason"], "repository");
}

#[test]
fn hotspots_session_loss_is_not_reported_as_repository_loss() {
    let command = InsightsCommand::Hotspots { since: Some(0) };
    let cases =
        [shared_errors::Error::RemotePeerClosed, shared_errors::Error::RemoteSessionUnavailable];
    assert_eq!(cases.len(), 2);
    for error in cases {
        let output = insights::unavailable_for(&command, error.into())
            .expect("session loss is unavailable data");
        assert_eq!(output.result["state"], "unavailable");
        assert_eq!(output.result["reason"], "remoteSession");
        assert_eq!(output.exit_code(), 0);
    }
}

#[test]
fn insights_on_a_non_repository_return_typed_unavailable() {
    let directory = tempfile::tempdir().expect("directory");
    let cases: &[(&[&str], &str, &str)] = &[
        (&["insights", "activity"], "state", "unavailable"),
        (&["insights", "hotspots", "--since", "0"], "state", "unavailable"),
        (&["insights", "coupling", "file.txt"], "status", "unavailable"),
        (&["insights", "prs"], "kind", "unavailable"),
        (&["insights", "ci", "--number", "1"], "kind", "unavailable"),
    ];
    assert!(!cases.is_empty());
    for (command, field, expected) in cases {
        let (exit, reply) = common::json_in(directory.path(), *command);
        assert_eq!(exit, 0, "{reply}");
        assert_eq!(reply["status"], "success", "{reply}");
        assert_eq!(reply["result"][*field], *expected, "{reply}");
    }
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
fn invalid_remote_grant_does_not_become_an_unavailable_insight() {
    let global = GlobalArgs {
        remote: Some(Path::new("/run/gitvane").to_path_buf()),
        grant: Some("invalid-label".to_owned()),
        ..GlobalArgs::default()
    };
    let kinds = [InsightsKind::Messages, InsightsKind::Size];
    assert!(!kinds.is_empty());
    for kind in kinds {
        let denied = gitvane_cli::Failure::Local(shared_errors::Error::Validation {
            reason: "the daemon grants no repository with this label".to_owned(),
        });
        let result = insights::unavailable_open(denied, &global, kind);
        let error = result.expect_err("invalid grant must fail");
        assert_eq!(error.code(), "validation");
        assert_eq!(error.exit_code(), gitvane_cli::reply::EXIT_INVALID_INPUT);
    }
    let commands = [
        InsightsCommand::Hotspots { since: Some(0) },
        InsightsCommand::Coupling { path: common::TRACKED.to_owned() },
    ];
    assert!(!commands.is_empty());
    for command in commands {
        let denied = gitvane_cli::Failure::Local(shared_errors::Error::Validation {
            reason: "the daemon grants no repository with this label".to_owned(),
        });
        let error =
            insights::unavailable_for(&command, denied).expect_err("invalid grant must fail");
        assert_eq!(error.code(), "validation");
        assert_eq!(error.exit_code(), gitvane_cli::reply::EXIT_INVALID_INPUT);
    }
}

#[test]
fn refused_insight_reads_preserve_authorization_error() {
    let denied = gitvane_cli::Failure::Remote {
        code: "repository_not_in_session",
        class: shared_errors::ErrorClass::Refused,
        message: "repository scope refused".to_owned(),
    };
    let output = insights::present_coupling(Err(denied), common::TRACKED);
    assert_eq!(
        output.expect_err("scope refusal must fail").exit_code(),
        gitvane_cli::reply::EXIT_REFUSED
    );
}

#[test]
fn pr_link_does_not_classify_remote_authorization_as_unavailable() {
    let denied = gitvane_cli::Failure::Remote {
        code: "repository_not_in_session",
        class: shared_errors::ErrorClass::Refused,
        message: "repository scope refused".to_owned(),
    };
    assert!(!gitvane_cli::commands::pr::unavailable_target_failure(&denied));
    let lost = gitvane_cli::Failure::Local(shared_errors::Error::RemoteSessionUnavailable);
    assert!(gitvane_cli::commands::pr::unavailable_target_failure(&lost));
}

#[test]
fn hotspots_json_reports_git_failure_when_history_status_fails() {
    let fixture = common::repository();
    let reference = fixture.path.join(".git/refs/heads/broken");
    std::fs::write(reference, format!("{BROKEN_REF_OID}\n")).expect("broken history ref");
    assert!(git_engine::get_commit_graph(fixture.path.to_str().expect("repository path")).is_err());
    let (exit, reply) = common::json_in(&fixture.path, ["insights", "hotspots", "--since", "0"]);
    assert_eq!(exit, i32::from(gitvane_cli::reply::EXIT_INTERNAL), "{reply}");
    common::assert_failure(&reply, "git", "internal");
}

#[test]
fn hotspots_cli_preserves_transient_read_states() {
    let cases = [
        (workspace_runtime::file_hotspots::FileHotspots::IndexBuilding, "indexing"),
        (workspace_runtime::file_hotspots::FileHotspots::SnapshotReplaced, "changed"),
    ];
    assert!(!cases.is_empty());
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
    let initial = insights::hotspots_unavailable("remote session lost during read".to_owned())
        .expect("typed unavailable output");
    let shutdown = shared_errors::Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure =
        insights::settle(&InsightsCommand::Hotspots { since: None }, Ok(initial), Err(shutdown))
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

    let failure =
        insights::settle(&InsightsCommand::Hotspots { since: None }, Ok(available), Err(shutdown))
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
    let failure =
        insights::settle(&InsightsCommand::Owners { since: Some(0) }, Ok(available), Err(shutdown))
            .expect_err("shutdown failure must remain typed");
    assert_eq!(failure.code(), "repo");
    let failure = insights::unavailable_for(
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
    let refusal = insights::unavailable_for(
        &InsightsCommand::Owners { since: Some(0) },
        shared_errors::Error::ProviderRepositoryNotAdmitted {
            repository: "missing remote grant".to_owned(),
        }
        .into(),
    )
    .expect_err("missing remote grant is authorization refusal");
    assert_eq!(refusal.code(), "provider_repository_not_admitted");
    assert_eq!(refusal.exit_code(), gitvane_cli::reply::EXIT_REFUSED);
}

#[test]
fn coupling_shutdown_failure_does_not_report_ready_relations() {
    let ready = gitvane_cli::Output::new(
        "insights.coupling",
        &serde_json::json!({ "status": "ready" }),
        "Coupling based on recent commits\n".to_owned(),
    )
    .expect("ready output");
    let shutdown = shared_errors::Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let error = insights::settle(
        &InsightsCommand::Coupling { path: "src/a.ts".to_owned() },
        Ok(ready),
        Err(shutdown),
    )
    .expect_err("repository read failure must remain typed");
    assert_eq!(error.code(), "repo");
}

#[test]
fn coupling_remote_shutdown_loss_is_typed_unavailable() {
    let ready = gitvane_cli::Output::new(
        "insights.coupling",
        &serde_json::json!({ "status": "ready" }),
        "Coupling based on recent commits\n".to_owned(),
    )
    .expect("ready output");
    let lost = shared_errors::Error::RemotePeerClosed;

    let output = insights::settle(
        &InsightsCommand::Coupling { path: "src/a.ts".to_owned() },
        Ok(ready),
        Err(lost),
    )
    .expect("unavailable coupling");

    assert_eq!(output.result["status"], "unavailable");
    assert_eq!(output.result["reason"], "remoteSession");
}

#[test]
fn coupling_denied_read_fails() {
    let denied = gitvane_cli::reply::Failure::Remote {
        code: "repository_not_in_session",
        class: shared_errors::ErrorClass::Refused,
        message: "repository access denied".to_owned(),
    };

    let failure = insights::present_coupling(Err(denied), "src/a.ts")
        .expect_err("denied coupling read must fail");

    assert_eq!(failure.message(), "repository access denied");
}

#[test]
fn coupling_remote_repository_loss_is_typed_unavailable() {
    let errors = [
        shared_errors::Error::RepositoryPathUnavailable { path: "missing".into() },
        shared_errors::Error::RepositoryNotFound { path: "missing".into() },
    ];
    assert_eq!(errors.len(), 2);
    for error in errors {
        let code = error.code();
        let local = gitvane_cli::reply::Failure::Local(error);
        let remote = gitvane_cli::reply::Failure::Remote {
            code,
            class: shared_errors::ErrorClass::NotFound,
            message: "unrelated diagnostic".to_owned(),
        };
        for failure in [local, remote] {
            let output = insights::present_coupling(Err(failure), "src/a.ts")
                .expect("typed repository loss must be unavailable");
            assert_eq!(output.result["status"], "unavailable");
            assert_eq!(output.result["reason"], "repository");
            assert_eq!(output.exit_code(), 0);
        }
    }
}

#[tokio::test]
async fn coupling_remote_session_loss_is_typed_unavailable() {
    let lost = shared_errors::Error::RemotePeerClosed;

    let output = insights::present_coupling(Err(lost.into()), "src/a.ts")
        .expect("transport loss must be unavailable");
    assert_eq!(output.result["status"], "unavailable");
    assert_eq!(output.result["reason"], "remoteSession");

    let directory = tempfile::tempdir().expect("directory");
    let runtime = directory.path().join("missing-runtime");
    let global = GlobalArgs {
        remote: Some(runtime),
        grant: Some("main".to_owned()),
        ..GlobalArgs::default()
    };
    let output = commands::run(
        Command::Insights {
            command: InsightsCommand::Coupling { path: common::TRACKED.to_owned() },
        },
        &global,
    )
    .await
    .expect("missing runtime is an unavailable result");
    assert_eq!(output.result["status"], "unavailable");
    assert_eq!(output.result["reason"], "remoteSession");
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
fn insight_read_failure_wins_over_session_loss_during_close() {
    use shared_errors::{Error, ErrorClass};

    let global = GlobalArgs {
        remote: Some(Path::new("/run/gitvane").to_path_buf()),
        ..GlobalArgs::default()
    };
    let kinds = [InsightsKind::Messages, InsightsKind::Size];
    let failures = [
        ("repository_not_in_session", ErrorClass::Refused),
        ("remote_protocol", ErrorClass::Transport),
    ];
    assert_eq!(kinds.len(), 2);
    assert_eq!(failures.len(), 2);
    for kind in kinds {
        for (code, class) in failures {
            let read = gitvane_cli::Failure::Remote {
                code,
                class,
                message: "remote read failed".to_owned(),
            };
            let result =
                insights::settle_messages_size(Err(read), Err(Error::RemotePeerClosed), kind);
            let error = result.expect_err("read failure must win");
            assert_eq!(error.code(), code);
            assert_eq!(error.class(), class);
            assert!(error.message().contains("remote read failed"));
        }
        let output = insights::unavailable_open(
            gitvane_cli::Failure::Local(Error::RemotePeerClosed),
            &global,
            kind,
        )
        .expect("session loss is an unavailable insight");
        let result = insights::settle_messages_size(Ok(output), Err(Error::RemotePeerClosed), kind)
            .expect("successful read with lost session remains unavailable");
        let field = if matches!(kind, InsightsKind::Messages) { "availability" } else { "status" };
        assert_eq!(result.result[field], "unavailable");
    }
}

#[test]
fn coupling_malformed_read_fails() {
    let malformed = workspace_runtime::reads::ReadResult::FileHotspots(
        workspace_runtime::file_hotspots::FileHotspots::IndexBuilding,
    );

    let failure = insights::present_coupling(Ok(malformed), "src/a.ts")
        .expect_err("malformed coupling response must fail");

    assert!(failure.message().contains("does not match its operation"));
}

#[tokio::test]
async fn hotspots_dispatch_keeps_shutdown_failure_typed() {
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
fn terminal_output_keeps_column_tabs_and_escapes_field_tabs() {
    assert_eq!(gitvane_cli::output::terminal_safe("flow\tstatus\n"), "flow\tstatus\n");
    assert_eq!(gitvane_cli::output::terminal_safe_field("untrusted\tvalue"), "untrusted\\tvalue");
}

#[test]
fn terminal_output_escapes_flow_name_line_breaks() {
    assert_eq!(
        gitvane_cli::output::terminal_safe_field("deploy\nforged-row\u{001b}[31m"),
        "deploy\\nforged-row\\u{1b}[31m"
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
    let parsed = Cli::try_parse_from(["gv", "insights", "coupling", "src/a.ts", "--json"])
        .expect("coupling command");
    assert!(parsed.global.json);
    assert_eq!(
        parsed.command,
        Command::Insights {
            command: gitvane_cli::commands::insights::InsightsCommand::Coupling {
                path: "src/a.ts".to_owned(),
            },
        }
    );
    let fixture = common::repository();
    let (status, reply) = json_in(&fixture.path, ["insights", "coupling", common::TRACKED]);
    assert_eq!(status, 0);
    assert_eq!(reply["result"]["status"], "ready");
    assert_eq!(reply["result"]["windowCommits"], 1);
    assert_eq!(reply["result"]["eligibleCommits"], 1);
    assert_eq!(reply["result"]["observedPaths"], serde_json::json!([common::TRACKED]));
    assert_eq!(reply["result"]["unobservedPaths"], serde_json::json!([]));
    assert_eq!(reply["result"]["relations"].as_array().expect("relations").len(), 0);
    let (status, missing) = json_in(&fixture.path, ["insights", "coupling", "missing.txt"]);
    assert_eq!(status, 0);
    assert_eq!(missing["result"]["status"], "ready");
    assert_eq!(missing["result"]["observedPaths"], serde_json::json!([]));
    assert_eq!(missing["result"]["unobservedPaths"], serde_json::json!(["missing.txt"]));
    let missing_text = gv_in(&fixture.path, ["insights", "coupling", "missing.txt"]);
    assert!(missing_text.status.success());
    assert_eq!(missing_text.stdout, b"Coupling unavailable\n");
    let unavailable_path = fixture.path.join("missing-repository");
    let output = gv([
        "insights",
        "coupling",
        common::TRACKED,
        "--repo",
        unavailable_path.to_str().expect("repository path"),
        "--json",
    ]);
    assert!(output.status.success());
    let unavailable: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(unavailable["result"]["status"], "unavailable");
    assert_eq!(unavailable["result"]["reason"], "repository");
    let expected = Cli {
        global: GlobalArgs {
            interactive_credentials: false,
            repo: Some("repo with spaces".into()),
            json: true,
            remote: None,
            daemon: None,
            grant: None,
        },
        command: Command::Worktree { command: WorktreeCommand::List { status: false } },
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
fn coupling_missing_explicit_repository_is_typed_unavailable() {
    let fixture = common::repository();
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing-repository");
    let output = gv_in(
        &fixture.path,
        [
            "insights",
            "coupling",
            common::TRACKED,
            "--repo",
            missing.to_str().expect("repository path"),
            "--json",
        ],
    );
    assert!(output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json reply");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["status"], "unavailable");
    assert_eq!(reply["result"]["reason"], "repository");
}

#[test]
fn explicit_repository_permission_error_is_unavailable() {
    let selected = Path::new("denied-repository");
    let error = gitvane_cli::target::canonicalized_repository_path(
        selected,
        Err(std::io::Error::from(IoErrorKind::PermissionDenied)),
    )
    .expect_err("repository selection must fail");
    assert!(matches!(
        error,
        gitvane_cli::Failure::Local(shared_errors::Error::RepositoryPathUnavailable { path })
            if path.as_path() == selected
    ));
}

#[test]
fn explicit_repository_host_io_error_remains_an_error() {
    let selected = Path::new("unreadable-repository");
    let error = gitvane_cli::target::canonicalized_repository_path(
        selected,
        Err(std::io::Error::from(IoErrorKind::Other)),
    )
    .expect_err("host I/O failure must fail");
    assert!(matches!(
        error,
        gitvane_cli::Failure::Local(shared_errors::Error::Repo {
            operation: "cli_repository_selection",
            path: Some(path),
            ..
        }) if path.as_path() == selected
    ));
}

#[test]
fn explicit_repository_nondirectory_path_is_unavailable() {
    let selected = Path::new("nondirectory-repository");
    let error = gitvane_cli::target::canonicalized_repository_path(
        selected,
        Err(std::io::Error::from(IoErrorKind::NotADirectory)),
    )
    .expect_err("repository selection must fail");
    assert!(matches!(
        error,
        gitvane_cli::Failure::Local(shared_errors::Error::RepositoryPathUnavailable { path })
            if path.as_path() == selected
    ));
}

#[test]
fn coupling_explicit_repository_symlink_loop_is_a_failure() {
    let directory = tempfile::tempdir().expect("directory");
    let loop_path = directory.path().join("loop-repository");
    std::os::unix::fs::symlink("loop-repository", &loop_path).expect("symlink loop");
    let (status, reply) = json_in(&loop_path, ["insights", "coupling", common::TRACKED]);
    assert_ne!(status, 0);
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "repo");
}

#[test]
fn coupling_text_derives_percent_from_recomputed_counts() {
    const COMPANION: &str = "companion.txt";
    const SHARED_COMMITS: usize = 3;
    let fixture = common::repository();
    for sequence in 0..SHARED_COMMITS {
        std::fs::write(fixture.path.join(common::TRACKED), sequence.to_string()).expect("source");
        std::fs::write(fixture.path.join(COMPANION), sequence.to_string()).expect("companion");
        let mut index = fixture.repo.index().expect("index");
        index.add_path(std::path::Path::new(common::TRACKED)).expect("stage source");
        index.add_path(std::path::Path::new(COMPANION)).expect("stage companion");
        index.write().expect("write index");
        let tree = fixture.repo.find_tree(index.write_tree().expect("tree id")).expect("tree");
        let parent = fixture.repo.head().expect("head").peel_to_commit().expect("parent");
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
        fixture
            .repo
            .commit(Some("HEAD"), &signature, &signature, "pair", &tree, &[&parent])
            .expect("commit pair");
    }
    let (status, reply) = json_in(&fixture.path, ["insights", "coupling", common::TRACKED]);
    assert_eq!(status, 0);
    let relations = reply["result"]["relations"].as_array().expect("relations");
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0]["support"], serde_json::json!(SHARED_COMMITS));
    assert_eq!(relations[0]["pathCommits"], serde_json::json!(SHARED_COMMITS + 1));
    assert!(relations[0].get("score").is_none());
    let text = gv_in(&fixture.path, ["insights", "coupling", common::TRACKED]);
    assert!(text.status.success());
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .contains("companion.txt: 75% (3 shared / 4 path commits)")
    );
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
fn preview_configuration_commands_are_parsed() {
    assert!(Cli::try_parse_from(["gv", "preview", "config", "show", "pull_request:1"]).is_ok());
    assert!(Cli::try_parse_from(["gv", "preview", "config", "detect", "pull_request:1"]).is_ok());
    assert!(
        Cli::try_parse_from([
            "gv",
            "preview",
            "config",
            "approve",
            "pull_request:1",
            "a".repeat(64).as_str()
        ])
        .is_ok()
    );
    assert!(Cli::try_parse_from(["gv", "preview", "config", "approve", "pull_request:1"]).is_err());
    assert!(Cli::try_parse_from(["gv", "preview", "export", "pull_request:1"]).is_ok());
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
    sql.upsert_provider_repository(provider.clone()).await.expect("provider");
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
    let version_output = String::from_utf8(version.stdout).unwrap();
    let label =
        version_output.strip_prefix("gv ").and_then(|rest| rest.strip_suffix('\n')).unwrap();
    let schema = format!(" schema {}", store::engine::ENGINE_FORMAT);
    let commit = label
        .strip_prefix(env!("CARGO_PKG_VERSION"))
        .and_then(|rest| rest.strip_suffix(schema.as_str()))
        .unwrap();
    let hash = commit.strip_prefix(" (").and_then(|rest| rest.strip_suffix(')'));
    assert!(
        commit.is_empty()
            || hash.is_some_and(|text| {
                (1..=40).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
            }),
        "{label}"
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
