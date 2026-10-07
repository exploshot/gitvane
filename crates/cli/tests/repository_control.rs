use crate::common;
use serde_json::Value;
use shared_types::{AppSettings, BranchIntegrationDefault, RepositoryUnavailableReason};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

#[cfg(unix)]
const UNREADABLE_DIRECTORY_MODE: u32 = 0o000;

fn gv(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .args(args)
        .output()
        .expect("gv")
}

fn json(data: &Path, args: &[&str]) -> Value {
    let output = gv(data, args);
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("JSON reply")
}

#[test]
fn repository_paths_are_inspected_without_opening_or_recording_a_repository() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).expect("repository directory");
    let canonical = repository.canonicalize().expect("canonical path");
    let selected = root.path().join(".").join("repository");
    let missing = root.path().join("missing");
    let data = root.path().join("uncreated-data");
    let selected = selected.to_str().expect("selected path");
    let missing = missing.to_str().expect("missing path");

    let resolved =
        json(&data, &["--repo", missing, "--json", "repo", "path", "canonicalize", selected]);
    assert_eq!(resolved["status"], "success", "{resolved}");
    assert_eq!(resolved["command"], "repo.path.canonicalize");
    assert_eq!(resolved["result"], canonical.to_str().expect("canonical path text"));
    let human = gv(&data, &["repo", "path", "canonicalize", selected]);
    assert!(human.status.success(), "{human:?}");
    assert_eq!(human.stdout, format!("{}\n", canonical.display()).as_bytes());

    let present = json(&data, &["--repo", missing, "--json", "repo", "path", "probe", selected]);
    assert_eq!(present["status"], "success", "{present}");
    assert_eq!(present["command"], "repo.path.probe");
    assert_eq!(present["result"], true);
    let absent = json(&data, &["--json", "repo", "path", "probe", missing]);
    assert_eq!(absent["status"], "success", "{absent}");
    assert_eq!(absent["result"], false);
    let human = gv(&data, &["repo", "path", "probe", missing]);
    assert!(human.status.success(), "{human:?}");
    assert_eq!(human.stdout, b"false\n");

    let failed = json(&data, &["--json", "repo", "path", "canonicalize", missing]);
    assert_eq!(failed["status"], "failure", "{failed}");
    assert_eq!(failed["code"], "repo");
    assert_eq!(failed["class"], "internal");
    let human = gv(&data, &["repo", "path", "canonicalize", missing]);
    assert!(!human.status.success(), "{human:?}");
    assert!(String::from_utf8_lossy(&human.stderr).contains("canonicalize_repository_path"));
    for operation in ["canonicalize", "probe"] {
        let refused = json(
            &data,
            &[
                "--remote",
                root.path().to_str().expect("remote runtime"),
                "--grant",
                "main",
                "--json",
                "repo",
                "path",
                operation,
                selected,
            ],
        );
        assert_eq!(refused["status"], "failure", "{refused}");
        assert_eq!(refused["code"], "validation");
        assert_eq!(refused["class"], "invalid_input");
    }
    assert!(!data.exists(), "path inspection created application data");
}

#[test]
fn open_list_and_revoke_repository_grant_with_typed_missing_path() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("UTF-8 fixture");
    let opened = json(data.path(), &["--json", "repo", "open", path]);
    assert_eq!(opened["status"], "success", "{opened}");
    assert_eq!(opened["result"]["kind"], "local");
    assert_eq!(opened["result"]["path"], path);

    let listed = json(data.path(), &["--json", "repo", "grant", "list"]);
    assert_eq!(listed["result"]["grants"].as_array().expect("grants").len(), 1);
    assert!(listed["result"]["grants"][0]["active"].is_null());
    let identity = listed["result"]["grants"][0]["identity"].as_str().expect("identity");
    let revoked = json(data.path(), &["--json", "repo", "grant", "revoke", identity]);
    assert_eq!(revoked["result"]["removedFromStore"], true);
    assert_eq!(revoked["result"]["activeGuiScopesRemainAuthorizedUntilReadmission"], true);
    let empty = json(data.path(), &["--json", "repo", "grant", "list"]);
    assert_eq!(empty["result"]["grants"].as_array().expect("grants").len(), 0);

    let missing = data.path().join("missing");
    let failure = json(data.path(), &["--json", "repo", "open", missing.to_str().expect("path")]);
    assert_eq!(failure["status"], "failure");
    assert_eq!(failure["code"], "repo");
}

#[test]
fn remote_grant_revoke_refuses_without_changing_the_gui_store() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let runtime = tempfile::tempdir().expect("runtime");
    let path = fixture.path.to_str().expect("path");
    let opened = json(data.path(), &["--json", "repo", "open", path]);
    assert_eq!(opened["status"], "success", "{opened}");
    let before = json(data.path(), &["--json", "repo", "grant", "list"]);
    let grants = before["result"]["grants"].as_array().expect("grants");
    assert_eq!(grants.len(), 1);
    let identity = grants[0]["identity"].as_str().expect("identity");

    let refused = json(
        data.path(),
        &[
            "--remote",
            runtime.path().to_str().expect("runtime path"),
            "--grant",
            "main",
            "--json",
            "repo",
            "grant",
            "revoke",
            identity,
        ],
    );
    assert_eq!(refused["status"], "failure", "{refused}");
    assert_eq!(refused["code"], "validation");
    assert_eq!(refused["class"], "invalid_input");
    let after = json(data.path(), &["--json", "repo", "grant", "list"]);
    assert_eq!(after["result"]["grants"], before["result"]["grants"]);
}

#[test]
fn grant_revocation_human_reply_explains_active_gui_scope_limit() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let opened = json(data.path(), &["--json", "repo", "open", path]);
    assert_eq!(opened["status"], "success", "{opened}");
    let listed = json(data.path(), &["--json", "repo", "grant", "list"]);
    let identity = listed["result"]["grants"][0]["identity"].as_str().expect("identity");
    let revoked = gv(data.path(), &["repo", "grant", "revoke", identity]);
    assert!(revoked.status.success());
    let message = String::from_utf8_lossy(&revoked.stdout);
    assert!(message.contains("GUI scopes that are already active remain authorized"), "{message}");
    assert!(message.contains("until the GUI process re-admits"), "{message}");
}

#[test]
fn identity_worktree_state_and_human_output_are_available() {
    let fixture = common::repository();
    let mut config = fixture.repo.config().expect("config");
    config.set_str("user.name", common::AUTHOR).expect("name");
    config.set_str("user.email", common::EMAIL).expect("email");
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let identity = json(data.path(), &["--repo", path, "--json", "repo", "identity"]);
    assert_eq!(identity["status"], "success");
    let directory_identity = shared_types::RepositoryIdentity::from_directory(&fixture.path)
        .expect("directory identity");
    assert_eq!(identity["result"]["repository"], directory_identity.as_str());
    assert!(identity["result"].get("repositoryPath").is_none());
    assert!(identity["result"]["commit"].is_object());
    assert!(identity["result"]["changeToken"].as_str().is_some());

    let state = json(data.path(), &["--repo", path, "--json", "repo", "state"]);
    assert!(state["result"]["worktree"].is_object(), "{state}");
    let states = json(data.path(), &["--repo", path, "--json", "repo", "state", path]);
    assert_eq!(states["result"].as_array().expect("worktree states").len(), 1);
    let normalized = json(data.path(), &["--repo", path, "--json", "repo", "state", "."]);
    assert_eq!(normalized["status"], "success", "{normalized}");
    assert_eq!(normalized["result"][0]["path"], path);
    assert!(normalized["result"][0]["state"].is_object(), "{normalized}");
    let missing = data.path().join("missing-worktree");
    let unavailable = json(
        data.path(),
        &["--repo", path, "--json", "repo", "state", missing.to_str().expect("missing path")],
    );
    assert_eq!(unavailable["status"], "success", "{unavailable}");
    assert!(unavailable["result"][0]["state"].is_null());
    assert!(unavailable["result"][0]["error"].as_str().is_some());
    assert!(unavailable["result"][0]["unavailableReason"].is_null());
    let human = gv(data.path(), &["--repo", path, "repo", "state"]);
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout).contains("available"));
}

#[test]
fn unknown_worktree_paths_share_a_registered_worktree_refusal() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let missing = data.path().join("missing");
    let invalid = data.path().join("invalid");
    std::fs::create_dir(&invalid).expect("invalid directory");
    let paths = [missing.to_str().expect("missing path"), invalid.to_str().expect("invalid path")];
    let result =
        json(data.path(), &["--repo", path, "--json", "repo", "state", paths[0], paths[1]]);
    assert_eq!(result["status"], "success", "{result}");
    let reads = result["result"].as_array().expect("state reads");
    assert_eq!(reads.len(), paths.len());
    for read in reads {
        assert!(read["state"].is_null());
        assert!(read["error"].as_str().expect("typed error").contains("no worktree matches"));
        assert!(read["unavailableReason"].is_null());
    }
    assert_eq!(reads[0]["error"], reads[1]["error"]);
}

#[cfg(unix)]
#[test]
fn inaccessible_unregistered_worktree_path_does_not_disclose_permission_state() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let parent = data.path().join("inaccessible");
    std::fs::create_dir(&parent).expect("parent directory");
    let path = parent.join("worktree");
    let permissions = std::fs::metadata(&parent).expect("parent metadata").permissions();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(UNREADABLE_DIRECTORY_MODE))
        .expect("restrict directory");
    let result = json(
        data.path(),
        &[
            "--repo",
            fixture.path.to_str().expect("repo path"),
            "--json",
            "repo",
            "state",
            path.to_str().expect("worktree path"),
        ],
    );
    std::fs::set_permissions(&parent, permissions).expect("restore directory");
    assert_eq!(result["status"], "success", "{result}");
    assert!(result["result"][0]["state"].is_null());
    assert!(
        result["result"][0]["error"].as_str().expect("typed error").contains("no worktree matches")
    );
    assert!(result["result"][0]["unavailableReason"].is_null());
}

#[test]
fn local_index_snapshot_reads_rebuild_but_progress_reports_unavailable_owner() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let indexed = json(data.path(), &["--repo", path, "--json", "graph", "index-status"]);
    assert_eq!(indexed["status"], "success", "{indexed}");
    assert_eq!(indexed["result"]["isComplete"], true);
    assert_eq!(indexed["result"]["indexedCount"], 1);
    let snapshot = indexed["result"]["snapshot"].as_str().expect("snapshot");

    let progress =
        json(data.path(), &["--repo", path, "--json", "graph", "index-progress", snapshot]);
    assert_eq!(progress["status"], "failure", "{progress}");
    assert_eq!(progress["code"], "process_state_unavailable");
    assert_eq!(progress["class"], "unavailable");
    assert!(progress["message"].as_str().expect("message").contains("history index progress"));
    assert!(progress["message"].as_str().expect("message").contains("GUI or another gv process"));

    let range =
        json(data.path(), &["--repo", path, "--json", "graph", "range", snapshot, "0", "1"]);
    assert_eq!(range["status"], "success", "{range}");
    assert_eq!(range["result"]["nodes"].as_array().expect("nodes").len(), 1);
    assert_eq!(range["result"]["nodes"][0]["sha"], fixture.head.to_string());

    let position = json(
        data.path(),
        &["--repo", path, "--json", "graph", "position", snapshot, &fixture.head.to_string()],
    );
    assert_eq!(position["status"], "success", "{position}");
    assert_eq!(position["result"], 0);
}

fn assert_index_subcommands_reject_parent_option(option: &str, value: &str) {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let indexed = json(data.path(), &["--repo", path, "--json", "graph", "index-status"]);
    assert_eq!(indexed["status"], "success", "{indexed}");
    let snapshot = indexed["result"]["snapshot"].as_str().expect("snapshot");
    let sha = fixture.head.to_string();
    let commands: [&[&str]; 4] = [
        &["index-status"],
        &["index-progress", snapshot],
        &["range", snapshot, "0", "1"],
        &["position", snapshot, &sha],
    ];
    for command in commands {
        let mut args = vec!["--repo", path, "--json", "graph", option, value];
        args.extend_from_slice(command);
        let rejected = json(data.path(), &args);
        assert_eq!(rejected["status"], "failure", "{rejected}");
        assert_eq!(rejected["code"], "validation", "{rejected}");
        assert_eq!(rejected["class"], "invalid_input", "{rejected}");
        assert!(
            rejected["message"]
                .as_str()
                .expect("message")
                .contains("graph paging options cannot be used with indexed subcommands"),
            "{rejected}"
        );
    }
}

#[test]
fn graph_index_subcommands_reject_parent_limit() {
    assert_index_subcommands_reject_parent_option("--limit", "1");
}

#[test]
fn graph_index_subcommands_reject_parent_cursor() {
    assert_index_subcommands_reject_parent_option("--cursor", "ignored:0");
}

#[test]
fn local_index_reads_bind_snapshot_to_the_requested_filter_and_current_refs() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let oid = fixture.head.to_string();
    let indexed =
        json(data.path(), &["--repo", path, "--json", "graph", "index-status", "--solo-ref", &oid]);
    assert_eq!(indexed["status"], "success", "{indexed}");
    let snapshot = indexed["result"]["snapshot"].as_str().expect("snapshot");
    let range = json(
        data.path(),
        &["--repo", path, "--json", "graph", "range", snapshot, "0", "1", "--solo-ref", &oid],
    );
    assert_eq!(range["status"], "success", "{range}");
    assert_eq!(range["result"]["nodes"].as_array().expect("nodes").len(), 1);

    let wrong_filter =
        json(data.path(), &["--repo", path, "--json", "graph", "range", snapshot, "0", "1"]);
    assert_eq!(wrong_filter["status"], "failure", "{wrong_filter}");
    assert_eq!(wrong_filter["code"], "validation");

    fixture.repo.reference("refs/heads/new-tip", fixture.head, false, "fixture").expect("ref");
    let changed_refs = json(
        data.path(),
        &["--repo", path, "--json", "graph", "range", snapshot, "0", "1", "--solo-ref", &oid],
    );
    assert_eq!(changed_refs["status"], "failure", "{changed_refs}");
    assert_eq!(changed_refs["code"], "validation");
}

#[test]
fn watch_reports_a_repository_change() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let changed = fixture.path.join(common::TRACKED);
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        for index in 0..5 {
            std::fs::write(&changed, format!("change {index}\n")).expect("write change");
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let watched =
        json(data.path(), &["--repo", path, "--json", "repo", "watch", "--timeout-seconds", "5"]);
    writer.join().expect("writer");
    assert_eq!(watched["status"], "success", "{watched}");
    assert!(watched["result"]["event"]["sequence"].as_u64().is_some());
    assert!(watched["result"]["changeToken"].as_str().is_some());
}

#[test]
fn watch_human_text_reports_repository_unavailable_reason() {
    let event = workspace_runtime::repository_watch::RepositoryWatchEvent {
        subscription: 1,
        repo_path: "missing".to_owned(),
        generation: 1,
        sequence: 7,
        error: Some("repository disappeared".to_owned()),
        unavailable_reason: Some(RepositoryUnavailableReason::Missing),
        ref_changes: None,
    };
    assert_eq!(
        gitvane_cli::commands::repo::watch_event_text(&event),
        "unavailable (missing repository) 7: repository disappeared\n"
    );
}

#[test]
fn watch_human_text_reports_watcher_error_without_claiming_change() {
    let event = workspace_runtime::repository_watch::RepositoryWatchEvent {
        subscription: 1,
        repo_path: "repository".to_owned(),
        generation: 1,
        sequence: 8,
        error: Some("watcher failed\nretry".to_owned()),
        unavailable_reason: None,
        ref_changes: None,
    };
    assert_eq!(
        gitvane_cli::commands::repo::watch_event_text(&event),
        "error 8: watcher failed\\nretry\n"
    );
}

#[test]
fn agent_lease_controls_report_unavailable_local_state() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let listed = json(data.path(), &["--repo", path, "--json", "agent", "lease", "list"]);
    assert_eq!(listed["status"], "failure", "{listed}");
    assert_eq!(listed["code"], "process_state_unavailable");
    assert_eq!(listed["class"], "unavailable");
    assert!(listed["message"].as_str().expect("message").contains("GitVane GUI process"));
    let broken = json(
        data.path(),
        &["--repo", path, "--json", "agent", "lease", "break", "00000000000000000000000000000000"],
    );
    assert_eq!(broken["status"], "failure");
    assert_eq!(broken["code"], "process_state_unavailable");
    assert_eq!(broken["class"], "unavailable");
    assert!(broken["message"].as_str().expect("message").contains("GitVane GUI process"));
}

#[test]
fn job_issue_and_cross_process_controls_report_registry_owner() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let help = gv(data.path(), &["job", "progress", "--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("owning process"));
    let issued = json(data.path(), &["--repo", path, "--json", "job", "issue"]);
    assert_eq!(issued["status"], "success", "{issued}");
    assert!(issued["result"].as_u64().is_some());
    for command in ["progress", "cancel"] {
        let missing =
            json(data.path(), &["--repo", path, "--json", "job", command, "unknown", "1"]);
        assert_eq!(missing["status"], "failure");
        assert_eq!(missing["code"], "process_state_unavailable");
        assert_eq!(missing["class"], "unavailable");
        assert!(
            missing["message"].as_str().expect("message").contains("GUI or another gv process")
        );
    }
}

#[test]
fn settings_save_and_reload_review_dependency_and_branch_values() {
    let data = tempfile::tempdir().expect("data");
    let mut settings = AppSettings::default();
    settings.review_order.global.maximum_symbol_fanout += 1;
    settings.dependency_insights.offline_only = false;
    settings.dependency_insights.online_scan_enabled = true;
    settings.branch_integration.default_operation = BranchIntegrationDefault::Rebase;
    let encoded = serde_json::to_string(&settings).expect("settings JSON");
    let saved = json(data.path(), &["--json", "repo", "settings", "set", &encoded]);
    assert_eq!(saved["status"], "success", "{saved}");
    let loaded = json(data.path(), &["--json", "repo", "settings", "show"]);
    assert_eq!(loaded["result"], serde_json::to_value(&settings).expect("settings value"));
    let human = gv(data.path(), &["repo", "settings", "show"]);
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout).contains("branch integration Rebase"));

    let mut invalid = settings.clone();
    invalid.review_order.version += 1;
    let invalid = serde_json::to_string(&invalid).expect("invalid settings JSON");
    let failed = json(data.path(), &["--json", "repo", "settings", "set", &invalid]);
    assert_eq!(failed["status"], "failure");
    let after = json(data.path(), &["--json", "repo", "settings", "show"]);
    assert_eq!(after["result"], loaded["result"]);

    let store = json(data.path(), &["--json", "repo", "store"]);
    assert_eq!(store["status"], "success", "{store}");
    assert!(store["result"]["schemaVersion"].as_u64().is_some());
    assert_eq!(store["result"]["appSettingsRows"], 1);
}

#[test]
fn settings_set_rejects_partial_top_level_and_nested_objects_without_resetting_saved_values() {
    let data = tempfile::tempdir().expect("data");
    let mut settings = AppSettings::default();
    settings.review_order.global.maximum_symbol_fanout += 1;
    settings.dependency_insights.online_scan_enabled = true;
    settings.dependency_insights.offline_only = false;
    settings.branch_integration.default_operation = BranchIntegrationDefault::Rebase;
    let complete = serde_json::to_string(&settings).expect("complete settings");
    let saved = json(data.path(), &["--json", "repo", "settings", "set", &complete]);
    assert_eq!(saved["status"], "success", "{saved}");
    let patches = [
        serde_json::json!({"branchIntegration": {"defaultOperation": "merge"}}),
        serde_json::json!({
            "general": settings.general,
            "appearance": settings.appearance,
            "reviewOrder": settings.review_order,
            "dependencyInsights": settings.dependency_insights,
            "branchIntegration": {"defaultOperation": "merge"},
        }),
    ];
    for patch in patches {
        let encoded = serde_json::to_string(&patch).expect("partial settings");
        let rejected = json(data.path(), &["--json", "repo", "settings", "set", &encoded]);
        assert_eq!(rejected["status"], "failure", "{rejected}");
        assert_eq!(rejected["code"], "validation");
        let loaded = json(data.path(), &["--json", "repo", "settings", "show"]);
        assert_eq!(loaded["result"], saved["result"]);
    }
}

#[test]
fn settings_set_rejects_unknown_top_level_and_nested_fields_without_saving() {
    let data = tempfile::tempdir().expect("data");
    let mut settings = AppSettings::default();
    settings.general.restore_session_on_launch = true;
    let complete = serde_json::to_string(&settings).expect("complete settings");
    let saved = json(data.path(), &["--json", "repo", "settings", "set", &complete]);
    assert_eq!(saved["status"], "success", "{saved}");

    let mut top_level = serde_json::to_value(&settings).expect("settings value");
    top_level.as_object_mut().expect("settings object").insert("generel".to_owned(), Value::Null);
    let mut nested = serde_json::to_value(&settings).expect("settings value");
    nested["general"]
        .as_object_mut()
        .expect("general object")
        .insert("restoreSessionOnLauch".to_owned(), Value::Bool(false));
    for invalid in [top_level, nested] {
        let encoded = serde_json::to_string(&invalid).expect("invalid settings JSON");
        let rejected = json(data.path(), &["--json", "repo", "settings", "set", &encoded]);
        assert_eq!(rejected["status"], "failure", "{rejected}");
        assert_eq!(rejected["code"], "validation", "{rejected}");
        assert_eq!(rejected["class"], "invalid_input", "{rejected}");
        let loaded = json(data.path(), &["--json", "repo", "settings", "show"]);
        assert_eq!(loaded["result"], saved["result"]);
    }
}

#[test]
fn remote_settings_set_refuses_without_changing_the_gui_store() {
    let data = tempfile::tempdir().expect("data");
    let runtime = tempfile::tempdir().expect("runtime");
    let before = json(data.path(), &["--json", "repo", "settings", "show"]);
    assert_eq!(before["status"], "success", "{before}");
    let mut settings = AppSettings::default();
    settings.review_order.global.maximum_symbol_fanout += 1;
    let encoded = serde_json::to_string(&settings).expect("settings JSON");

    let refused = json(
        data.path(),
        &[
            "--remote",
            runtime.path().to_str().expect("runtime path"),
            "--grant",
            "main",
            "--json",
            "repo",
            "settings",
            "set",
            &encoded,
        ],
    );
    assert_eq!(refused["status"], "failure", "{refused}");
    assert_eq!(refused["code"], "validation");
    assert_eq!(refused["class"], "invalid_input");
    let after = json(data.path(), &["--json", "repo", "settings", "show"]);
    assert_eq!(after["result"], before["result"]);
}
