use clap::Parser;
use gitvane_cli::commands::programme::ProgrammeCommand;
use gitvane_cli::{Cli, Command};

#[test]
fn programme_ask_parses_options_and_revision() {
    let cli = Cli::try_parse_from([
        "gv",
        "programme",
        "ask",
        "programme-1",
        "GV-1",
        "--prompt",
        "Which path?",
        "--option",
        "Ship",
        "--option",
        "Wait",
        "--recommend",
        "2",
        "--revision",
        "3",
    ])
    .expect("parse programme ask");
    let Command::Programme {
        command: ProgrammeCommand::Ask { pr_key, options, recommend, revision, .. },
    } = cli.command
    else {
        panic!("expected programme ask");
    };
    assert_eq!(pr_key.as_deref(), Some("GV-1"));
    assert_eq!(options.len(), 2);
    assert_eq!(recommend, Some(2));
    assert_eq!(revision, 3);
}

#[test]
fn programme_answer_requires_question_hash() {
    assert!(
        Cli::try_parse_from([
            "gv",
            "programme",
            "answer",
            "programme-1",
            "GV-1",
            "question-1",
            "--option",
            "option-1",
            "--revision",
            "3",
        ])
        .is_err()
    );
}

#[test]
fn programme_navigation_and_window_parse_with_json() {
    let cases = [
        vec!["list", "--repo", "repository-1"],
        vec!["show", "programme-1"],
        vec!["next", "programme-1", "--limit", "3"],
        vec!["window", "programme-1"],
        vec![
            "window",
            "programme-1",
            "--start",
            "23:00",
            "--zone",
            "Europe/Berlin",
            "--days",
            "0,1,2",
            "--revision",
            "3",
        ],
        vec!["approve", "programme-1", "GV-1", "--revision", "3", "--content-hash", "hash"],
    ];
    let mut parsed = Vec::new();
    for arguments in cases {
        let mut argv = vec!["gv", "programme"];
        argv.extend(arguments);
        argv.push("--json");
        parsed.push(Cli::try_parse_from(argv).expect("parse programme command"));
    }
    assert_eq!(parsed.len(), 6);
    assert!(parsed.iter().all(|cli| cli.global.json));
    assert_eq!(parsed[0].global.repo.as_deref(), Some(std::path::Path::new("repository-1")));
    assert!(matches!(
        parsed[2].command,
        Command::Programme { command: ProgrammeCommand::Next { limit: 3, .. } }
    ));
}

#[test]
fn programme_approval_requires_revision_and_hash() {
    for extra in [vec!["--revision", "3"], vec!["--content-hash", "hash"]] {
        let mut argv = vec!["gv", "programme", "approve", "programme-1", "GV-1"];
        argv.extend(extra);
        assert!(Cli::try_parse_from(argv).is_err());
    }
    let valid = Cli::try_parse_from([
        "gv",
        "programme",
        "approve",
        "programme-1",
        "GV-1",
        "--revision",
        "3",
        "--content-hash",
        "hash",
    ]);
    assert!(valid.is_ok());
}

fn programme_json(directory: &std::path::Path, arguments: &[&str]) -> serde_json::Value {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory)
        .arg("--json")
        .arg("programme")
        .args(arguments)
        .output()
        .expect("gv programme");
    serde_json::from_slice(&output.stdout).expect("programme JSON")
}

#[test]
fn programme_cli_json_routes_saved_unavailable_prs_and_rejects_stale_writes() {
    use shared_types::programme::*;
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let mut snapshot =
        workspace_runtime::programme_actions::create(&store, "Release".to_owned(), 1)
            .expect("create")
            .snapshot;
    let id = snapshot.programme.id.clone();
    snapshot.programme.repository_ids.push("missing".to_owned());
    snapshot.groups.push(ProgrammeGroup {
        id: "group".to_owned(),
        programme_id: id.clone(),
        label: "Group".to_owned(),
        order: 0,
    });
    snapshot.prs.push(ProgrammePr {
        id: "pr".to_owned(),
        programme_id: id.clone(),
        key: "GV-1".to_owned(),
        source: ProgrammePrSource::Local { branch_ref: "refs/heads/feature".to_owned() },
        repository_id: "missing".to_owned(),
        repository_state: ProgrammeRepositoryState::Available,
        group_id: "group".to_owned(),
        title: "Feature".to_owned(),
        stack_id: None,
        stack_position: None,
        status: ProgrammePrStatus::NotStarted,
        ci: ProgrammeCiStatus::Green,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: ProgrammeSize::S,
        estimated_minutes: Some(5),
        updated_at_ms: 1,
    });
    snapshot.programme.revision = 2;
    store::refresh_programme_content_hashes(&mut snapshot).expect("hashes");
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_programme_at_revision(&store, snapshot, 1).expect("save");
    let listed = programme_json(directory.path(), &["list", "--repo", "missing"]);
    assert_eq!(listed["status"], "success", "{listed}");
    assert_eq!(listed["result"].as_array().expect("programmes").len(), 1);
    let shown = programme_json(directory.path(), &["show", &id]);
    assert_eq!(shown["status"], "success", "{shown}");
    assert_eq!(shown["result"]["snapshot"]["prs"].as_array().expect("PRs").len(), 1);
    assert_eq!(shown["result"]["snapshot"]["prs"][0]["repositoryState"]["kind"], "unavailable");
    let ranked = programme_json(directory.path(), &["next", &id, "--limit", "1"]);
    assert_eq!(ranked["status"], "success", "{ranked}");
    assert_eq!(ranked["result"].as_array().expect("ranked").len(), 1);
    assert_eq!(ranked["result"][0]["bucket"], "waiting");
    let approval = programme_json(
        directory.path(),
        &["approve", &id, "GV-1", "--revision", "1", "--content-hash", &hash],
    );
    assert_eq!(approval["status"], "failure", "{approval}");
    assert_eq!(approval["code"], "programme_revision_stale");
    let window = programme_json(
        directory.path(),
        &[
            "window",
            &id,
            "--start",
            "23:00",
            "--zone",
            "Europe/Berlin",
            "--days",
            "0,1",
            "--revision",
            "2",
        ],
    );
    assert_eq!(window["status"], "success", "{window}");
    assert_eq!(window["result"]["snapshot"]["programme"]["revision"], 3);
    let loaded_window = programme_json(directory.path(), &["window", &id]);
    assert_eq!(loaded_window["result"]["localStart"], "23:00");
    let stale_window =
        programme_json(directory.path(), &["window", &id, "--disable", "--revision", "2"]);
    assert_eq!(stale_window["status"], "failure", "{stale_window}");
    assert_eq!(stale_window["code"], "programme_revision_stale");
}
