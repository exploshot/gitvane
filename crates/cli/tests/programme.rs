use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::{Command, programme::ProgrammeCommand};
use shared_types::programme::{
    Programme, ProgrammeCiStatus, ProgrammeGroup, ProgrammePr, ProgrammePrSource,
    ProgrammePrStatus, ProgrammeRepositoryState, ProgrammeSize, ProgrammeSnapshot,
};
use std::process::Command as ProcessCommand;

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
