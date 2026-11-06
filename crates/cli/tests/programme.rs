use crate::common;

use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::{Command, programme::ProgrammeCommand};
use shared_types::programme::{
    Programme, ProgrammeCiStatus, ProgrammeGroup, ProgrammePr, ProgrammePrSource,
    ProgrammePrStatus, ProgrammeRepository, ProgrammeRepositoryState, ProgrammeSize,
    ProgrammeSnapshot,
};
use std::process::Command as ProcessCommand;
use store::{LocalDirectoryPath, RecordId, RepositoryRecord, SqlStore};

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPOSITORY_ID: &str = "11111111111111111111111111111111";

#[test]
fn programme_approve_parses_revision_and_content_hash() {
    let cli = Cli::try_parse_from([
        "gv",
        "programme",
        "approve",
        "programme-1",
        "GV-2",
        "--revision",
        "7",
        "--content-hash",
        HASH,
    ])
    .expect("programme approve command");
    assert!(matches!(
        cli.command,
        Command::Programme {
            command: ProgrammeCommand::Approve {
                programme_id,
                pr_key,
                revision: 7,
                content_hash
            }
        } if programme_id == "programme-1" && pr_key == "GV-2" && content_hash == HASH
    ));
}

#[tokio::test]
async fn programme_approve_cli_persists_a_per_pr_receipt() {
    let directory = tempfile::tempdir().expect("programme data directory");
    let git_repository = git2::Repository::init(directory.path()).expect("Git repository");
    let git_directory = git_repository.path().canonicalize().expect("canonical Git directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let repository = store::RepositoryRecord {
        id: store::RecordId::parse(REPOSITORY_ID).expect("repository ID"),
        canonical_git_dir: store::LocalDirectoryPath::parse(
            git_directory.to_str().expect("Git directory path"),
        )
        .expect("local directory"),
        display_name: "Fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.upsert_repository(repository).await.expect("repository");
    let mut snapshot = ProgrammeSnapshot {
        programme: Programme {
            id: "programme-1".to_owned(),
            title: "Fixture".to_owned(),
            revision: 1,
            content_hash: HASH.to_owned(),
            repository_ids: vec![REPOSITORY_ID.to_owned()],
            agent_questions_enabled: false,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        groups: vec![ProgrammeGroup {
            id: "group-1".to_owned(),
            programme_id: "programme-1".to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs: vec![ProgrammePr {
            id: "pr-1".to_owned(),
            programme_id: "programme-1".to_owned(),
            key: "GV-1".to_owned(),
            source: ProgrammePrSource::Local { branch_ref: "refs/heads/gv-1".to_owned() },
            repository_id: REPOSITORY_ID.to_owned(),
            repository: ProgrammeRepository::unresolved(REPOSITORY_ID),
            repository_state: ProgrammeRepositoryState::Available,
            group_id: "group-1".to_owned(),
            title: "Build".to_owned(),
            stack_id: None,
            stack_position: None,
            status: ProgrammePrStatus::NotStarted,
            ci: ProgrammeCiStatus::Unknown,
            content_hash: HASH.to_owned(),
            steps: Vec::new(),
            verify_checks: Vec::new(),
            size: ProgrammeSize::S,
            estimated_minutes: None,
            updated_at_ms: 1,
        }],
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
    };
    assert_eq!(snapshot.prs.len(), 1);
    store::refresh_programme_content_hashes(&mut snapshot).expect("programme hashes");
    let material_hash = snapshot.prs[0].content_hash.clone();
    store::save_programme_at_revision(&store, snapshot, None).expect("seed programme");
    store.close().await.expect("close store");
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "programme",
            "approve",
            "programme-1",
            "GV-1",
            "--revision",
            "1",
            "--content-hash",
            &material_hash,
            "--json",
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("run gv programme approve");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(reply["result"]["approval"]["approvedContentHash"], material_hash);
    assert_eq!(reply["result"]["programmeRevision"], 2);
    let store = store::open_app_sql_store(directory.path()).expect("reopen store");
    let saved = store::load_programme(&store, "programme-1").expect("load").expect("programme");
    assert_eq!(saved.approvals.len(), 1);
    assert_eq!(saved.approvals[0].approved_content_hash, material_hash);
}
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
        vec!["show", "programme-1", "--current", "GV-1"],
        vec!["next", "programme-1", "--limit", "3", "--current", "GV-1"],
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
        Command::Programme { command: ProgrammeCommand::Next { limit: 3, ref current, .. } }
            if current.as_deref() == Some("GV-1")
    ));
    assert!(matches!(
        parsed[1].command,
        Command::Programme { command: ProgrammeCommand::Show { ref current, .. } }
            if current.as_deref() == Some("GV-1")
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

fn save_repository_programme(store: &SqlStore, title: &str, repository_id: &RecordId) -> String {
    let mut snapshot = workspace_runtime::programme_actions::create(store, title.to_owned(), 1)
        .expect("create programme")
        .snapshot;
    let programme_id = snapshot.programme.id.clone();
    snapshot.programme.repository_ids.push(repository_id.as_str().to_owned());
    snapshot.programme.revision = 2;
    store::refresh_programme_content_hashes(&mut snapshot).expect("programme hashes");
    store::save_programme_at_revision(store, snapshot, 1).expect("save programme");
    programme_id
}

#[tokio::test]
async fn programme_list_repo_resolves_registered_repository_from_root_subdirectory_and_worktree() {
    let owner = common::repository();
    let unrelated = common::repository();
    let directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let owner_id = RecordId::generate().expect("owner id");
    let unrelated_id = RecordId::generate().expect("unrelated id");
    for (fixture, id) in [(&owner, &owner_id), (&unrelated, &unrelated_id)] {
        let identity = git_engine::repository_identity(fixture.path.to_str().expect("repo path"))
            .expect("repository identity");
        store
            .upsert_repository(RepositoryRecord {
                id: id.clone(),
                canonical_git_dir: LocalDirectoryPath::parse(
                    identity.to_str().expect("identity path"),
                )
                .expect("stored identity"),
                display_name: "Repository".to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            })
            .await
            .expect("register repository");
    }
    let matching_id = save_repository_programme(&store, "Matching", &owner_id);
    let unrelated_programme_id = save_repository_programme(&store, "Unrelated", &unrelated_id);
    let subdirectory = owner.path.join("nested");
    std::fs::create_dir(&subdirectory).expect("nested directory");
    let head = owner.repo.find_commit(owner.head).expect("head");
    let branch = owner.repo.branch("programme-linked", &head, false).expect("worktree branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked = owner.temp.path().join("programme-linked");
    owner.repo.worktree("programme-linked", &linked, Some(&options)).expect("linked worktree");

    let unfiltered = programme_json(directory.path(), &["list"]);
    assert_eq!(unfiltered["status"], "success", "{unfiltered}");
    assert_eq!(unfiltered["result"].as_array().expect("all programmes").len(), 2);
    for selected in [&owner.path, &subdirectory, &linked] {
        let listed = programme_json(
            directory.path(),
            &["list", "--repo", selected.to_str().expect("selected path")],
        );
        assert_eq!(listed["status"], "success", "{listed}");
        let programmes = listed["result"].as_array().expect("filtered programmes");
        assert_eq!(programmes.len(), 1, "{listed}");
        assert_eq!(programmes[0]["id"], matching_id);
        assert_ne!(programmes[0]["id"], unrelated_programme_id);
    }
}

#[test]
fn programme_list_repo_refuses_unregistered_repository() {
    let fixture = common::repository();
    let directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let unrelated_id = RecordId::generate().expect("unrelated id");
    save_repository_programme(&store, "Unrelated", &unrelated_id);
    let unfiltered = programme_json(directory.path(), &["list"]);
    assert_eq!(unfiltered["result"].as_array().expect("all programmes").len(), 1);

    let listed = programme_json(
        directory.path(),
        &["list", "--repo", fixture.path.to_str().expect("repository path")],
    );
    assert_eq!(listed["status"], "failure", "{listed}");
    assert_eq!(listed["code"], "record_not_found");
}

#[test]
fn programme_list_repo_refuses_unavailable_repository() {
    let directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let unrelated_id = RecordId::generate().expect("unrelated id");
    save_repository_programme(&store, "Unrelated", &unrelated_id);
    let unfiltered = programme_json(directory.path(), &["list"]);
    assert_eq!(unfiltered["result"].as_array().expect("all programmes").len(), 1);
    let missing = directory.path().join("missing");

    let listed =
        programme_json(directory.path(), &["list", "--repo", missing.to_str().expect("path")]);
    assert_eq!(listed["status"], "failure", "{listed}");
    assert_eq!(listed["code"], "repository_not_found");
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
        repository: ProgrammeRepository::unresolved("missing"),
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
    let listed = programme_json(directory.path(), &["list"]);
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
    assert_eq!(approval["code"], "programme_stale_revision");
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

#[test]
fn programme_cli_next_ranks_same_group_before_same_repository_for_current_work() {
    use shared_types::programme::*;
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let mut snapshot =
        workspace_runtime::programme_actions::create(&store, "Release".to_owned(), 1)
            .expect("create")
            .snapshot;
    let id = snapshot.programme.id.clone();
    snapshot.programme.repository_ids = vec!["repository-a".to_owned(), "repository-b".to_owned()];
    for (group, order) in [("current-group", 1), ("earlier-group", 0)] {
        snapshot.groups.push(ProgrammeGroup {
            id: group.to_owned(),
            programme_id: id.clone(),
            label: group.to_owned(),
            order,
        });
    }
    for (key, repository, group) in [
        ("GV-1", "repository-a", "current-group"),
        ("GV-2", "repository-b", "current-group"),
        ("GV-3", "repository-a", "earlier-group"),
    ] {
        snapshot.prs.push(ProgrammePr {
            id: key.to_lowercase(),
            programme_id: id.clone(),
            key: key.to_owned(),
            source: ProgrammePrSource::Local { branch_ref: format!("refs/heads/{key}") },
            repository_id: repository.to_owned(),
            repository: ProgrammeRepository::unresolved(&repository),
            repository_state: ProgrammeRepositoryState::Available,
            group_id: group.to_owned(),
            title: key.to_owned(),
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
    }
    snapshot.programme.revision = 2;
    store::refresh_programme_content_hashes(&mut snapshot).expect("hashes");
    store::save_programme_at_revision(&store, snapshot, 1).expect("save");
    let ranked_keys = |value: &serde_json::Value| -> Vec<(String, u64)> {
        value["result"]
            .as_array()
            .expect("ranked")
            .iter()
            .map(|item| {
                (
                    item["key"].as_str().expect("key").to_owned(),
                    item["reason"]["contextSwitchCost"].as_u64().expect("cost"),
                )
            })
            .collect()
    };
    let without_context = programme_json(directory.path(), &["next", &id]);
    assert_eq!(without_context["status"], "success", "{without_context}");
    let without_context = ranked_keys(&without_context);
    assert_eq!(without_context.len(), 3);
    assert_eq!(without_context[0].0, "GV-3");
    assert!(without_context.iter().all(|(_, cost)| *cost == 3));
    let with_context = programme_json(directory.path(), &["next", &id, "--current", "GV-1"]);
    assert_eq!(with_context["status"], "success", "{with_context}");
    let with_context = ranked_keys(&with_context);
    assert_eq!(with_context.len(), 3);
    assert_eq!(
        with_context,
        [("GV-1".to_owned(), 0), ("GV-2".to_owned(), 1), ("GV-3".to_owned(), 2)]
    );
    let shown = programme_json(directory.path(), &["show", &id, "--current", "GV-2"]);
    assert_eq!(shown["status"], "success", "{shown}");
    let shown = ranked_keys(&serde_json::json!({ "result": shown["result"]["next"] }));
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0], ("GV-2".to_owned(), 0));
    assert_eq!(shown[1], ("GV-1".to_owned(), 1));
}
