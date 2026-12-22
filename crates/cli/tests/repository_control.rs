use crate::common;
use gitvane_cli::commands::repo::settings_key_names;
use serde_json::{Value, json};
use shared_types::{AppSettings, RepositoryUnavailableReason};
use std::collections::HashSet;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

#[cfg(unix)]
const UNREADABLE_DIRECTORY_MODE: u32 = 0o000;
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;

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

fn gv_with_home(data: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
        .args(args)
        .output()
        .expect("gv")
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
fn local_index_snapshot_range_and_position_reads_rebuild() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let indexed = json(data.path(), &["--repo", path, "--json", "graph", "index-status"]);
    assert_eq!(indexed["status"], "success", "{indexed}");
    assert_eq!(indexed["result"]["isComplete"], true);
    assert_eq!(indexed["result"]["indexedCount"], 1);
    let snapshot = indexed["result"]["snapshot"].as_str().expect("snapshot");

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
                .contains("graph page options cannot be used with graph subcommands"),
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
        impact: Default::default(),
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
        impact: Default::default(),
    };
    assert_eq!(
        gitvane_cli::commands::repo::watch_event_text(&event),
        "error 8: watcher failed\\nretry\n"
    );
}

#[test]
fn agent_lease_controls_report_empty_local_state_without_an_owner() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    #[cfg(unix)]
    std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .expect("private data directory");
    let path = fixture.path.to_str().expect("path");
    let listed = json(data.path(), &["--repo", path, "--json", "agent", "lease", "list"]);
    assert_eq!(listed["status"], "success", "{listed}");
    assert_eq!(listed["result"].as_array().expect("lease list").len(), 0);
    let broken = json(
        data.path(),
        &["--repo", path, "--json", "agent", "lease", "break", "00000000000000000000000000000000"],
    );
    assert_eq!(broken["status"], "failure");
    assert_eq!(broken["code"], "agent_lease_owner_stale");
    assert_eq!(broken["class"], "unavailable");
    assert!(!broken["message"].as_str().expect("message").contains("GitVane GUI process"));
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
            missing["message"]
                .as_str()
                .expect("message")
                .contains("GUI or a reachable gitvane-daemon")
        );
    }
}

#[test]
fn settings_show_and_set_application_and_repository_scopes() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let args = ["--repo", path, "--json", "repo", "settings", "show"];
    let initial = json(data.path(), &args);
    assert_eq!(initial["status"], "success", "{initial}");
    assert_eq!(initial["result"]["repository"]["structuralMergeEnabled"], true);
    assert!(initial["result"]["app"]["appearance"].is_object());

    let disabled = json(
        data.path(),
        &[
            "--repo",
            path,
            "--json",
            "repo",
            "settings",
            "set",
            "repository.structuralMergeEnabled",
            "false",
        ],
    );
    assert_eq!(disabled["status"], "success", "{disabled}");
    assert_eq!(disabled["result"]["repository"]["structuralMergeEnabled"], false);
    let app = json(
        data.path(),
        &[
            "--repo",
            path,
            "--json",
            "repo",
            "settings",
            "set",
            "app.branchIntegration.defaultOperation",
            "rebase",
        ],
    );
    assert_eq!(app["status"], "success", "{app}");
    assert_eq!(app["result"]["app"]["branchIntegration"]["defaultOperation"], "rebase");
    assert_eq!(app["result"]["repository"]["structuralMergeEnabled"], false);
    let loaded = json(data.path(), &args);
    assert_eq!(loaded["result"], app["result"]);
    let text = gv(data.path(), &["--repo", path, "repo", "settings", "show"]);
    assert!(text.status.success());
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("repository: structural merge disabled")
    );
}

#[test]
fn top_level_settings_set_performance_and_keyboard() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let performance =
        json(data.path(), &["--json", "settings", "set", "performance.graphPageSize", "1000"]);
    assert_eq!(performance["status"], "success", "{performance}");
    assert_eq!(performance["result"]["app"]["performance"]["graphPageSize"], 1000);
    let keyboard =
        json(data.path(), &["--json", "settings", "set", "keyboard.repo-fetch", "Mod+Alt+KeyF"]);
    assert_eq!(keyboard["status"], "success", "{keyboard}");
    assert_eq!(keyboard["result"]["app"]["keyboard"]["bindings"]["repo-fetch"], "Mod+Alt+KeyF");
    let shown = json(data.path(), &["--repo", path, "--json", "settings", "show"]);
    assert_eq!(shown["result"]["app"], keyboard["result"]["app"]);
    let without_repository = json(data.path(), &["--json", "settings", "show"]);
    assert_eq!(without_repository["result"]["app"], keyboard["result"]["app"]);
    let reset = json(data.path(), &["--json", "settings", "set", "keyboard.resetAll", "true"]);
    assert_eq!(reset["status"], "success", "{reset}");
    assert!(
        reset["result"]["app"]["keyboard"]["bindings"].as_object().expect("bindings").is_empty()
    );
    let reset_page =
        json(data.path(), &["--json", "settings", "set", "performance.graphPageSize", "default"]);
    assert_eq!(reset_page["result"]["app"]["performance"]["graphPageSize"], 5000);
}

#[test]
fn os_sandbox_setting_is_repository_scoped_and_labelled_weaker() {
    let first = common::repository();
    let second = common::repository();
    let data = tempfile::tempdir().expect("data");
    let first_path = first.path.to_str().expect("first repository");
    let second_path = second.path.to_str().expect("second repository");
    let before = json(data.path(), &["--repo", first_path, "--json", "repo", "settings", "show"]);
    assert_eq!(before["result"]["repository"]["osSandboxAgentsEnabled"], false);
    let enabled = json(
        data.path(),
        &[
            "--repo",
            first_path,
            "--json",
            "repo",
            "settings",
            "set",
            "repository.osSandboxAgentsEnabled",
            "true",
        ],
    );
    assert_eq!(enabled["status"], "success", "{enabled}");
    assert_eq!(enabled["result"]["repository"]["osSandboxAgentsEnabled"], true);
    let other = json(data.path(), &["--repo", second_path, "--json", "repo", "settings", "show"]);
    assert_eq!(other["result"]["repository"]["osSandboxAgentsEnabled"], false);
    let text = gv(data.path(), &["--repo", first_path, "repo", "settings", "show"]);
    assert!(text.status.success());
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .contains("OS sandbox agents (weaker isolation) enabled")
    );
}

#[test]
fn settings_set_preserves_review_dependency_and_store_validation() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let mut review_order = AppSettings::default().review_order;
    review_order.global.maximum_symbol_fanout += 1;
    let encoded = serde_json::to_string(&review_order).expect("review order JSON");
    let saved_review = json(
        data.path(),
        &["--repo", path, "--json", "repo", "settings", "set", "app.reviewOrder", &encoded],
    );
    assert_eq!(saved_review["status"], "success", "{saved_review}");
    assert_eq!(
        saved_review["result"]["app"]["reviewOrder"],
        serde_json::to_value(&review_order).expect("review order value")
    );
    let saved_dependency = json(
        data.path(),
        &[
            "--repo",
            path,
            "--json",
            "repo",
            "settings",
            "set",
            "app.dependencyInsights.networkMode",
            "offline",
        ],
    );
    assert_eq!(saved_dependency["status"], "success", "{saved_dependency}");
    assert_eq!(saved_dependency["result"]["app"]["dependencyInsights"]["networkMode"], "offline");
    assert_eq!(
        saved_dependency["result"]["app"]["reviewOrder"],
        saved_review["result"]["app"]["reviewOrder"]
    );

    review_order.version += 1;
    let invalid = serde_json::to_string(&review_order).expect("invalid review order JSON");
    let refused = json(
        data.path(),
        &["--repo", path, "--json", "repo", "settings", "set", "app.reviewOrder", &invalid],
    );
    assert_eq!(refused["status"], "failure", "{refused}");
    assert_eq!(refused["code"], "review_order_rules", "{refused}");
    assert_eq!(refused["class"], "refused", "{refused}");
    let loaded = json(data.path(), &["--repo", path, "--json", "repo", "settings", "show"]);
    assert_eq!(loaded["result"], saved_dependency["result"]);
    let store = json(data.path(), &["--json", "repo", "store"]);
    assert_eq!(store["status"], "success", "{store}");
    assert!(store["result"]["schemaVersion"].as_u64().is_some());
    assert_eq!(store["result"]["appSettingsRows"], 1);
}

#[test]
fn settings_set_clears_the_remembered_feedback_email() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let set = |value: &str| {
        json(
            data.path(),
            &["--repo", path, "--json", "repo", "settings", "set", "app.feedback.lastEmail", value],
        )
    };
    let remembered = set("dev@example.test");
    assert_eq!(remembered["result"]["app"]["feedback"]["lastEmail"], "dev@example.test");
    let cleared = set("");
    assert_eq!(cleared["status"], "success", "{cleared}");
    assert_eq!(cleared["result"]["app"]["feedback"]["lastEmail"], "", "{cleared}");
}

#[test]
fn settings_set_rejects_unknown_keys_and_invalid_values() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let args = ["--repo", path, "--json", "repo", "settings", "show"];
    let before = json(data.path(), &args);
    for (key, value) in [
        ("repository.unknown", "true"),
        ("repository.structuralMergeEnabled", "maybe"),
        ("app.appearance.fontSizePx", "100"),
    ] {
        let refused =
            json(data.path(), &["--repo", path, "--json", "repo", "settings", "set", key, value]);
        assert_eq!(refused["status"], "failure", "{refused}");
        assert_eq!(refused["code"], "validation", "{refused}");
        assert_eq!(refused["class"], "invalid_input", "{refused}");
    }
    let after = json(data.path(), &args);
    assert_eq!(after["result"], before["result"]);
}

#[test]
fn top_level_settings_get_refuses_repository_keys_after_repository_set() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");

    for (key, value, expected) in [
        ("repository.structuralMergeEnabled", "false", json!(false)),
        ("repository.osSandboxAgentsEnabled", "true", json!(true)),
    ] {
        let stored =
            json(data.path(), &["--repo", path, "--json", "repo", "settings", "set", key, value]);
        assert_eq!(stored["status"], "success", "{key}: {stored}");

        let retrieved =
            json(data.path(), &["--repo", path, "--json", "repo", "settings", "get", key]);
        assert_eq!(retrieved["status"], "success", "{key}: {retrieved}");
        assert_eq!(retrieved["result"], expected, "{key}: {retrieved}");

        let refused_get = json(data.path(), &["--json", "settings", "get", key]);
        let refused_set = json(data.path(), &["--json", "settings", "set", key, value]);
        assert_eq!(refused_get["status"], "failure", "{key}: {refused_get}");
        assert_eq!(refused_get["code"], "validation", "{key}: {refused_get}");
        assert_eq!(refused_get["class"], "invalid_input", "{key}: {refused_get}");
        assert_eq!(
            refused_get["message"], "validation rejected input: unknown settings key",
            "{key}: {refused_get}"
        );
        for field in ["status", "code", "class", "message"] {
            assert_eq!(refused_get[field], refused_set[field], "{key}: {field}");
        }
    }
}

fn setting_sample<'a>(key: &str, review_order: &'a str) -> (&'a str, Value) {
    match key {
        "repository.structuralMergeEnabled" => ("false", json!(false)),
        "repository.osSandboxAgentsEnabled" => ("true", json!(true)),
        "repository.pullRequests.automaticSync" => ("false", json!(false)),
        "repository.git.fetch.prune" => ("true", json!(true)),
        "repository.git.fetch.tags" => ("false", json!(false)),
        "app.general.restoreSessionOnLaunch" => ("false", json!(false)),
        "app.appearance.density" => ("compact", json!("compact")),
        "app.appearance.theme" => ("dark", json!("dark")),
        "app.appearance.accent" => ("blue", json!("blue")),
        "app.appearance.syntaxScheme" => ("vivid", json!("vivid")),
        "app.appearance.syntaxColors" => {
            ("{\"rust.keyword\":\"#ff0000\"}", json!({"rust.keyword": "#ff0000"}))
        }
        "app.appearance.fontSizePx" => ("14", json!(14)),
        "app.appearance.scalePercent" => ("110", json!(110)),
        "app.appearance.contentWidth" => ("readable", json!("readable")),
        "app.appearance.graphHoverLineage" => ("both", json!("both")),
        "app.diffLayout" => ("split", json!("split")),
        "app.afterReviewSubmit" => ("close", json!("close")),
        "app.reviewOrder" => {
            (review_order, serde_json::from_str(review_order).expect("review order value"))
        }
        "app.dependencyInsights.networkMode" => ("offline", json!("offline")),
        "app.dependencyInsights.enabledEcosystems" => ("[\"npm\"]", json!(["npm"])),
        "app.dependencyInsights.syncCadenceHours" => ("12", json!(12)),
        "app.dependencyInsights.corpusBudgetBytes" => ("1073741824", json!(1073741824u64)),
        "app.branchIntegration.defaultOperation" => ("rebase", json!("rebase")),
        "app.branchIntegration.showChoiceMenu" => ("false", json!(false)),
        "app.performance.graphPageSize" => ("1000", json!(1000)),
        "app.performance.graphNodeLimit" => ("20000", json!(20000)),
        "app.performance.refreshIntervalMs" => ("20000", json!(20000)),
        "app.performance.reconciliationIntervalMs" => ("90000", json!(90000)),
        "app.performance.offlineQuotaBytes" => ("8589934592", json!(8589934592u64)),
        "app.performance.showEngineMetrics" => ("true", json!(true)),
        "keyboard.repo-fetch" => ("Mod+Alt+KeyK", json!("Mod+Alt+KeyK")),
        "keyboard.resetAll" => ("true", json!({})),
        "app.agents.reviewerCli" => ("claudeCode", json!("claudeCode")),
        "app.agents.featureCli" => ("claudeCode", json!("claudeCode")),
        "app.agents.conflictCli" => ("claudeCode", json!("claudeCode")),
        "app.agents.maxConcurrentAgents" => ("2", json!(2)),
        "app.agents.codexModel" => ("gpt-test-model", json!("gpt-test-model")),
        "app.agents.claudeCodeModel" => ("claude-test-model", json!("claude-test-model")),
        "app.sandboxing.isolationBackend" => ("microVm", json!("microVm")),
        "app.sandboxing.networkPolicy" => ("off", json!("off")),
        "app.sandboxing.cpuCount" => ("2", json!(2)),
        "app.sandboxing.memoryBytes" => ("1073741824", json!(1073741824u64)),
        "app.sandboxing.runtimeSeconds" => ("3600", json!(3600)),
        "app.sandboxing.outputBytes" => ("1048576", json!(1048576)),
        "app.sandboxing.microvmScratchRoot" => ("/Volumes/scratch", json!("/Volumes/scratch")),
        "app.worktrees.defaultParentTemplate" => {
            ("/tmp/{repo}/{branch}", json!("/tmp/{repo}/{branch}"))
        }
        "app.worktrees.branchPrefix" => ("task/", json!("task/")),
        "app.worktrees.pruneStaleOnOpen" => ("true", json!(true)),
        "app.diffScope" => ("scrolling", json!("scrolling")),
        "app.feedback.lastEmail" => ("dev@example.test", json!("dev@example.test")),
        "signing.format" => ("ssh", json!("ssh")),
        "signing.key" => ("test-signing-key", json!("test-signing-key")),
        "signing.commitSign" => ("true", json!(true)),
        "signing.tagSign" => ("false", json!(false)),
        "signing.gpgProgram" => ("/usr/bin/gpg", json!("/usr/bin/gpg")),
        "signing.sshProgram" => ("/usr/bin/ssh", json!("/usr/bin/ssh")),
        _ => panic!("missing sample for production setting key: {key}"),
    }
}

#[test]
fn every_settings_key_round_trips_through_get() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let home = tempfile::tempdir().expect("home");
    let path = fixture.path.to_str().expect("repository path");
    let review_order =
        serde_json::to_string(&AppSettings::default().review_order).expect("review order JSON");
    let keys: Vec<String> = settings_key_names().collect();
    let mut exercised = HashSet::new();
    for key in keys.iter().map(String::as_str) {
        assert!(exercised.insert(key), "duplicate production setting key: {key}");
        let (value, expected) = setting_sample(key, &review_order);
        let repository_scoped = key.starts_with("repository.");
        let set_args = if repository_scoped {
            vec!["--repo", path, "--json", "repo", "settings", "set", key, value]
        } else {
            vec!["--json", "settings", "set", key, value]
        };
        let set = gv_with_home(data.path(), home.path(), &set_args);
        assert!(set.status.success(), "{key}: {}", String::from_utf8_lossy(&set.stdout));
        let get_args = if repository_scoped {
            vec!["--repo", path, "--json", "repo", "settings", "get", key]
        } else {
            vec!["--json", "settings", "get", key]
        };
        let get = gv_with_home(data.path(), home.path(), &get_args);
        assert!(get.status.success(), "{key}: {}", String::from_utf8_lossy(&get.stdout));
        let reply: Value = serde_json::from_slice(&get.stdout).expect("get JSON reply");
        assert_eq!(reply["status"], "success", "{key}: {reply}");
        assert_eq!(reply["result"], expected, "{key}: {reply}");
        let text_args = if repository_scoped {
            vec!["--repo", path, "repo", "settings", "get", key]
        } else {
            vec!["settings", "get", key]
        };
        let text = gv_with_home(data.path(), home.path(), &text_args);
        let expected_text = match &expected {
            Value::String(value) => value.clone(),
            _ => expected.to_string(),
        };
        assert!(text.status.success(), "{key}: {}", String::from_utf8_lossy(&text.stderr));
        assert_eq!(text.stdout, format!("{expected_text}\n").as_bytes(), "{key}");
    }
    assert_eq!(exercised.len(), keys.len());
    assert!(exercised.len() >= 45);
    assert!(exercised.contains("app.agents.codexModel"));
    assert!(exercised.contains("app.agents.claudeCodeModel"));
}

fn assert_agent_model_setting(data: &Path, key: &str, value: &str) {
    let set = json(data, &["--json", "settings", "set", key, value]);
    assert_eq!(set["status"], "success", "{key}: {set}");

    let get = json(data, &["--json", "settings", "get", key]);
    assert_eq!(get["status"], "success", "{key}: {get}");
    assert_eq!(get["result"], value, "{key}: {get}");

    let invalid = json(data, &["--json", "settings", "set", key, " "]);
    assert_eq!(invalid["status"], "failure", "{key}: {invalid}");
    assert_eq!(invalid["code"], "validation", "{key}: {invalid}");
    assert_eq!(invalid["class"], "invalid_input", "{key}: {invalid}");
    assert_eq!(
        invalid["message"], "validation rejected input: invalid settings value",
        "{key}: {invalid}"
    );

    let unchanged = json(data, &["--json", "settings", "get", key]);
    assert_eq!(unchanged["result"], value, "{key}: {unchanged}");

    let reset = json(data, &["--json", "settings", "set", key, "default"]);
    assert_eq!(reset["status"], "success", "{key}: {reset}");

    let cleared = json(data, &["--json", "settings", "get", key]);
    assert_eq!(cleared["status"], "success", "{key}: {cleared}");
    assert!(cleared["result"].is_null(), "{key}: {cleared}");
}

#[test]
fn agent_model_settings_validate_and_clear_both_cli_models() {
    let data = tempfile::tempdir().expect("data");

    assert_agent_model_setting(data.path(), "app.agents.codexModel", "gpt-test-model");
    assert_agent_model_setting(data.path(), "app.agents.claudeCodeModel", "claude-test-model");
}

#[test]
fn top_level_settings_sets_worktree_defaults_for_the_gui_store() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("path");
    let result = json(
        data.path(),
        &["--json", "settings", "set", "worktrees.defaultParentTemplate", "/tmp/{repo}/{branch}"],
    );
    assert_eq!(result["status"], "success", "{result}");
    assert_eq!(
        result["result"]["app"]["worktrees"]["defaultParentTemplate"],
        "/tmp/{repo}/{branch}"
    );
    let result =
        json(data.path(), &["--json", "settings", "set", "worktrees.branchPrefix", "task/"]);
    assert_eq!(result["result"]["app"]["worktrees"]["branchPrefix"], "task/");
    let result =
        json(data.path(), &["--json", "settings", "set", "worktrees.pruneStaleOnOpen", "true"]);
    assert_eq!(result["result"]["app"]["worktrees"]["pruneStaleOnOpen"], true);
    let shown = json(data.path(), &["--repo", path, "--json", "settings", "show"]);
    assert_eq!(shown["result"]["app"]["worktrees"], result["result"]["app"]["worktrees"]);
}
