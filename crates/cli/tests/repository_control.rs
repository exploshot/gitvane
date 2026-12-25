use crate::common;
use serde_json::{Value, json};
use shared_types::AppSettings;
use std::collections::HashSet;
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

fn setting_sample<'a>(key: &str, review_order: &'a str) -> (&'a str, Value) {
    match key {
        "repository.structuralMergeEnabled" => ("false", json!(false)),
        "repository.pullRequests.automaticSync" => ("false", json!(false)),
        "repository.git.fetch.prune" => ("true", json!(true)),
        "repository.git.fetch.tags" => ("false", json!(false)),
        "app.automaticFetch.scope" => ("all", json!("all")),
        "app.automaticFetch.interval" => ("60", json!("60")),
        "app.automaticFetch.prune" => ("true", json!(true)),
        "app.general.restoreSessionOnLaunch" => ("false", json!(false)),
        "app.general.askBeforeMultilinePaste" => ("false", json!(false)),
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
        "app.appearance.markAgentCommits" => ("true", json!(true)),
        "app.versionCheck.automatic" => ("false", json!(false)),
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
        "agents.runs" => ("this-computer", json!("this-computer")),
        "app.agents.reviewerCli" => ("claudeCode", json!("claudeCode")),
        "app.agents.featureCli" => ("claudeCode", json!("claudeCode")),
        "app.agents.conflictCli" => ("claudeCode", json!("claudeCode")),
        "app.agents.maxConcurrentAgents" => ("2", json!(2)),
        "app.agents.codexModel" => ("gpt-test-model", json!("gpt-test-model")),
        "app.agents.claudeCodeModel" => ("claude-test-model", json!("claude-test-model")),
        "app.agents.antigravityModel" => ("gemini-test-model", json!("gemini-test-model")),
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
        "app.presence.shareWeeklyTotals" => ("true", json!(true)),
        "app.presence.showPointer" => ("on", json!("on")),
        "app.presence.relay" => ("own", json!("own")),
        "app.presence.relayUrl" => {
            ("https://relay.example.test", json!("https://relay.example.test"))
        }
        "app.notifications.checks" => ("failed", json!("failed")),
        "app.notifications.agentWaiting" => ("true", json!(true)),
        "app.notifications.agentFinished" => ("true", json!(true)),
        "app.notifications.agentFailed" => ("true", json!(true)),
        "app.notifications.nightBuild" => ("true", json!(true)),
        "app.notifications.reviewRequested" => ("true", json!(true)),
        "app.notifications.reviewReceived" => ("true", json!(true)),
        "app.notifications.titles" => ("true", json!(true)),
        "app.notifications.quietHours" => ("true", json!(true)),
        "app.notifications.quietFrom" => ("21:30", json!("21:30")),
        "app.notifications.quietUntil" => ("06:15", json!("06:15")),
        "app.notifications.nightSummaryAt" => ("09:05", json!("09:05")),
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
    let keys: Vec<String> = common::cli_settings_keys().collect();
    let mut exercised = HashSet::new();
    for key in keys.iter().map(String::as_str) {
        assert!(exercised.insert(key), "duplicate production setting key: {key}");
        let (value, expected) = setting_sample(key, &review_order);
        let repository_scoped = key.starts_with("repository.") || key == "agents.runs";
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

#[test]
fn agents_runs_choice_defaults_to_not_set_and_round_trips_through_get_and_set() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let get_args = ["--repo", path, "--json", "repo", "settings", "get", "agents.runs"];
    let unset = json(data.path(), &get_args);
    assert_eq!(unset["status"], "success", "{unset}");
    assert_eq!(unset["result"], "not set", "{unset}");
    let show = json(data.path(), &["--repo", path, "--json", "repo", "settings", "show"]);
    assert_eq!(show["result"]["agentsRuns"], "not set", "{show}");
    for value in ["not-allowed", "this-computer", "microvm"] {
        let set = json(
            data.path(),
            &["--repo", path, "--json", "repo", "settings", "set", "agents.runs", value],
        );
        assert_eq!(set["status"], "success", "{set}");
        let get = json(data.path(), &get_args);
        assert_eq!(get["result"], value, "{get}");
    }
    let invalid = json(
        data.path(),
        &["--repo", path, "--json", "repo", "settings", "set", "agents.runs", "bogus"],
    );
    assert_eq!(invalid["status"], "failure", "{invalid}");
    assert_eq!(invalid["code"], "validation", "{invalid}");
}

#[test]
fn a_program_without_a_terminal_reads_but_cannot_change_tool_permissions() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let settings = |args: &[&str]| {
        json(data.path(), &[&["--repo", path, "--json", "repo", "settings"][..], args].concat())
    };
    for (key, start) in [("agents.tools.read", "allowed"), ("agents.tools.delivery", "ask-me")] {
        for value in ["allowed", "ask-me", "not-allowed"] {
            let set = settings(&["set", key, value]);
            assert_eq!(set["status"], "failure", "{set}");
            assert_eq!(set["code"], "validation", "{set}");
            assert!(set["message"].as_str().expect("message").contains("terminal"), "{set}");
        }
        assert_eq!(settings(&["get", key])["result"], start);
    }
    assert_eq!(settings(&["get", "agents.tools.unknown"])["status"], "failure");
}

#[test]
fn confirm_fork_requires_a_full_commit_id_and_records_it_for_the_repository() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let path = fixture.path.to_str().expect("repository path");
    let short = json(data.path(), &["--repo", path, "--json", "repo", "confirm-fork", "abc1234"]);
    assert_eq!(short["status"], "failure", "{short}");
    assert_eq!(short["code"], "validation", "{short}");
    let commit = "a".repeat(40);
    let confirmed = json(data.path(), &["--repo", path, "--json", "repo", "confirm-fork", &commit]);
    assert_eq!(confirmed["status"], "success", "{confirmed}");
    assert_eq!(confirmed["result"], commit, "{confirmed}");
    let confirmed_again =
        json(data.path(), &["--repo", path, "--json", "repo", "confirm-fork", &commit]);
    assert_eq!(confirmed_again["status"], "success", "{confirmed_again}");
}
