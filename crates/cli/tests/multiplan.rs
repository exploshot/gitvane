use crate::common;

use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::{Command, multiplan::MultiplanCommand};
use shared_types::multiplan::{
    Multiplan, MultiplanBuildState, MultiplanCiStatus, MultiplanDependencyKind, MultiplanGroup,
    MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanRepository,
    MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot,
};
use std::process::Command as ProcessCommand;
use store::{LocalDirectoryPath, RecordId, RepositoryRecord, SqlStore};

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPOSITORY_ID: &str = "11111111111111111111111111111111";

#[test]
fn multiplan_approve_parses_revision_and_content_hash() {
    let cli = Cli::try_parse_from([
        "gv",
        "multiplan",
        "approve",
        "multiplan-1",
        "GV-2",
        "--revision",
        "7",
        "--content-hash",
        HASH,
    ])
    .expect("multiplan approve command");
    assert!(matches!(
        cli.command,
        Command::Multiplan {
            command: MultiplanCommand::Approve {
                multiplan_id,
                pr_key,
                revision: 7,
                content_hash
            }
        } if multiplan_id == "multiplan-1" && pr_key == "GV-2" && content_hash == HASH
    ));
}

#[tokio::test]
async fn multiplan_approve_cli_persists_a_per_pr_receipt() {
    let directory = tempfile::tempdir().expect("multiplan data directory");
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
    let mut snapshot = MultiplanSnapshot {
        multiplan: Multiplan {
            id: "multiplan-1".to_owned(),
            title: "Fixture".to_owned(),
            revision: 1,
            content_hash: HASH.to_owned(),
            repository_ids: vec![REPOSITORY_ID.to_owned()],
            agent_questions_enabled: false,
            goal: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        groups: vec![MultiplanGroup {
            id: "group-1".to_owned(),
            multiplan_id: "multiplan-1".to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs: vec![MultiplanPr {
            id: "pr-1".to_owned(),
            multiplan_id: "multiplan-1".to_owned(),
            key: "GV-1".to_owned(),
            source: MultiplanPrSource::Local { branch_ref: "refs/heads/gv-1".to_owned() },
            repository_id: REPOSITORY_ID.to_owned(),
            repository: MultiplanRepository::unresolved(REPOSITORY_ID),
            repository_state: MultiplanRepositoryState::Available,
            group_id: "group-1".to_owned(),
            title: "Build".to_owned(),
            stack_id: None,
            stack_position: None,
            status: MultiplanPrStatus::NotStarted,
            ci: MultiplanCiStatus::Unknown,
            live_state: None,
            content_hash: HASH.to_owned(),
            steps: Vec::new(),
            verify_checks: Vec::new(),
            size: MultiplanSize::S,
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
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("multiplan hashes");
    let material_hash = snapshot.prs[0].content_hash.clone();
    store::save_multiplan_at_revision(&store, snapshot, None).expect("seed multiplan");
    store.close().await.expect("close store");
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "multiplan",
            "approve",
            "multiplan-1",
            "GV-1",
            "--revision",
            "1",
            "--content-hash",
            &material_hash,
            "--json",
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("run gv multiplan approve");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(reply["result"]["approval"]["approvedContentHash"], material_hash);
    assert_eq!(reply["result"]["multiplanRevision"], 2);
    let store = store::open_app_sql_store(directory.path()).expect("reopen store");
    let saved = store::load_multiplan(&store, "multiplan-1").expect("load").expect("multiplan");
    assert_eq!(saved.approvals.len(), 1);
    assert_eq!(saved.approvals[0].approved_content_hash, material_hash);
}
#[test]
fn multiplan_ask_parses_options_and_revision() {
    let cli = Cli::try_parse_from([
        "gv",
        "multiplan",
        "ask",
        "multiplan-1",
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
    .expect("parse multiplan ask");
    let Command::Multiplan {
        command: MultiplanCommand::Ask { pr_key, options, recommend, revision, .. },
    } = cli.command
    else {
        panic!("expected multiplan ask");
    };
    assert_eq!(pr_key.as_deref(), Some("GV-1"));
    assert_eq!(options.len(), 2);
    assert_eq!(recommend, Some(2));
    assert_eq!(revision, 3);
}

#[test]
fn multiplan_answer_requires_question_hash() {
    assert!(
        Cli::try_parse_from([
            "gv",
            "multiplan",
            "answer",
            "multiplan-1",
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
fn multiplan_navigation_and_window_parse_with_json() {
    let cases = [
        vec!["list", "--repo", "repository-1"],
        vec!["show", "multiplan-1", "--current", "GV-1"],
        vec!["next", "multiplan-1", "--limit", "3", "--current", "GV-1"],
        vec!["window", "multiplan-1"],
        vec![
            "window",
            "multiplan-1",
            "--start",
            "23:00",
            "--zone",
            "Europe/Berlin",
            "--days",
            "0,1,2",
            "--revision",
            "3",
        ],
        vec!["approve", "multiplan-1", "GV-1", "--revision", "3", "--content-hash", "hash"],
    ];
    let mut parsed = Vec::new();
    for arguments in cases {
        let mut argv = vec!["gv", "multiplan"];
        argv.extend(arguments);
        argv.push("--json");
        parsed.push(Cli::try_parse_from(argv).expect("parse multiplan command"));
    }
    assert_eq!(parsed.len(), 6);
    assert!(parsed.iter().all(|cli| cli.global.json));
    assert_eq!(parsed[0].global.repo.as_deref(), Some(std::path::Path::new("repository-1")));
    assert!(matches!(
        parsed[2].command,
        Command::Multiplan { command: MultiplanCommand::Next { limit: 3, ref current, .. } }
            if current.as_deref() == Some("GV-1")
    ));
    assert!(matches!(
        parsed[1].command,
        Command::Multiplan { command: MultiplanCommand::Show { ref current, .. } }
            if current.as_deref() == Some("GV-1")
    ));
}

#[test]
fn multiplan_approval_requires_revision_and_hash() {
    for extra in [vec!["--revision", "3"], vec!["--content-hash", "hash"]] {
        let mut argv = vec!["gv", "multiplan", "approve", "multiplan-1", "GV-1"];
        argv.extend(extra);
        assert!(Cli::try_parse_from(argv).is_err());
    }
    let valid = Cli::try_parse_from([
        "gv",
        "multiplan",
        "approve",
        "multiplan-1",
        "GV-1",
        "--revision",
        "3",
        "--content-hash",
        "hash",
    ]);
    assert!(valid.is_ok());
}

fn multiplan_json(directory: &std::path::Path, arguments: &[&str]) -> serde_json::Value {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory)
        .arg("--json")
        .arg("multiplan")
        .args(arguments)
        .output()
        .expect("gv multiplan");
    serde_json::from_slice(&output.stdout).expect("multiplan JSON")
}

fn save_repository_multiplan(store: &SqlStore, title: &str, repository_id: &RecordId) -> String {
    let mut snapshot = workspace_runtime::multiplan_actions::create(store, title.to_owned(), 1)
        .expect("create multiplan")
        .snapshot;
    let multiplan_id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids.push(repository_id.as_str().to_owned());
    snapshot.multiplan.revision = 2;
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("multiplan hashes");
    store::save_multiplan_at_revision(store, snapshot, 1).expect("save multiplan");
    multiplan_id
}

#[tokio::test]
async fn multiplan_list_repo_resolves_registered_repository_from_root_subdirectory_and_worktree() {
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
    let matching_id = save_repository_multiplan(&store, "Matching", &owner_id);
    let unrelated_multiplan_id = save_repository_multiplan(&store, "Unrelated", &unrelated_id);
    let subdirectory = owner.path.join("nested");
    std::fs::create_dir(&subdirectory).expect("nested directory");
    let head = owner.repo.find_commit(owner.head).expect("head");
    let branch = owner.repo.branch("multiplan-linked", &head, false).expect("worktree branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked = owner.temp.path().join("multiplan-linked");
    owner.repo.worktree("multiplan-linked", &linked, Some(&options)).expect("linked worktree");

    let unfiltered = multiplan_json(directory.path(), &["list"]);
    assert_eq!(unfiltered["status"], "success", "{unfiltered}");
    assert_eq!(unfiltered["result"].as_array().expect("all multiplans").len(), 2);
    for selected in [&owner.path, &subdirectory, &linked] {
        let listed = multiplan_json(
            directory.path(),
            &["list", "--repo", selected.to_str().expect("selected path")],
        );
        assert_eq!(listed["status"], "success", "{listed}");
        let multiplans = listed["result"].as_array().expect("filtered multiplans");
        assert_eq!(multiplans.len(), 1, "{listed}");
        assert_eq!(multiplans[0]["id"], matching_id);
        assert_ne!(multiplans[0]["id"], unrelated_multiplan_id);
    }
}

#[test]
fn multiplan_list_repo_refuses_unregistered_repository() {
    let fixture = common::repository();
    let directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let unrelated_id = RecordId::generate().expect("unrelated id");
    save_repository_multiplan(&store, "Unrelated", &unrelated_id);
    let unfiltered = multiplan_json(directory.path(), &["list"]);
    assert_eq!(unfiltered["result"].as_array().expect("all multiplans").len(), 1);

    let listed = multiplan_json(
        directory.path(),
        &["list", "--repo", fixture.path.to_str().expect("repository path")],
    );
    assert_eq!(listed["status"], "failure", "{listed}");
    assert_eq!(listed["code"], "record_not_found");
}

#[test]
fn multiplan_list_repo_refuses_unavailable_repository() {
    let directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let unrelated_id = RecordId::generate().expect("unrelated id");
    save_repository_multiplan(&store, "Unrelated", &unrelated_id);
    let unfiltered = multiplan_json(directory.path(), &["list"]);
    assert_eq!(unfiltered["result"].as_array().expect("all multiplans").len(), 1);
    let missing = directory.path().join("missing");

    let listed =
        multiplan_json(directory.path(), &["list", "--repo", missing.to_str().expect("path")]);
    assert_eq!(listed["status"], "failure", "{listed}");
    assert_eq!(listed["code"], "repository_not_found");
}

#[test]
fn multiplan_cli_json_routes_saved_unavailable_prs_and_rejects_stale_writes() {
    use shared_types::multiplan::*;
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let mut snapshot =
        workspace_runtime::multiplan_actions::create(&store, "Release".to_owned(), 1)
            .expect("create")
            .snapshot;
    let id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids.push("missing".to_owned());
    snapshot.groups.push(MultiplanGroup {
        id: "group".to_owned(),
        multiplan_id: id.clone(),
        label: "Group".to_owned(),
        order: 0,
    });
    snapshot.prs.push(MultiplanPr {
        id: "pr".to_owned(),
        multiplan_id: id.clone(),
        key: "GV-1".to_owned(),
        source: MultiplanPrSource::Local { branch_ref: "refs/heads/feature".to_owned() },
        repository_id: "missing".to_owned(),
        repository: MultiplanRepository::unresolved("missing"),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: "Feature".to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::NotStarted,
        ci: MultiplanCiStatus::Green,
        live_state: None,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: Some(5),
        updated_at_ms: 1,
    });
    snapshot.multiplan.revision = 2;
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_multiplan_at_revision(&store, snapshot, 1).expect("save");
    let listed = multiplan_json(directory.path(), &["list"]);
    assert_eq!(listed["status"], "success", "{listed}");
    assert_eq!(listed["result"].as_array().expect("multiplans").len(), 1);
    let shown = multiplan_json(directory.path(), &["show", &id]);
    assert_eq!(shown["status"], "success", "{shown}");
    assert_eq!(shown["result"]["snapshot"]["prs"].as_array().expect("PRs").len(), 1);
    assert_eq!(
        shown["result"]["snapshot"]["prs"][0]["repositoryState"]["kind"],
        "notOpenedLocally"
    );
    let ranked = multiplan_json(directory.path(), &["next", &id, "--limit", "1"]);
    assert_eq!(ranked["status"], "success", "{ranked}");
    assert_eq!(ranked["result"].as_array().expect("ranked").len(), 1);
    assert_eq!(ranked["result"][0]["bucket"], "waiting");
    let approval = multiplan_json(
        directory.path(),
        &["approve", &id, "GV-1", "--revision", "1", "--content-hash", &hash],
    );
    assert_eq!(approval["status"], "failure", "{approval}");
    assert_eq!(approval["code"], "multiplan_stale_revision");
    let window = multiplan_json(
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
    assert_eq!(window["result"]["snapshot"]["multiplan"]["revision"], 3);
    let loaded_window = multiplan_json(directory.path(), &["window", &id]);
    assert_eq!(loaded_window["result"]["localStart"], "23:00");
    let stale_window =
        multiplan_json(directory.path(), &["window", &id, "--disable", "--revision", "2"]);
    assert_eq!(stale_window["status"], "failure", "{stale_window}");
    assert_eq!(stale_window["code"], "multiplan_revision_stale");
}

#[test]
fn multiplan_cli_next_ranks_same_group_before_same_repository_for_current_work() {
    use shared_types::multiplan::*;
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let mut snapshot =
        workspace_runtime::multiplan_actions::create(&store, "Release".to_owned(), 1)
            .expect("create")
            .snapshot;
    let id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids = vec!["repository-a".to_owned(), "repository-b".to_owned()];
    for (group, order) in [("current-group", 1), ("earlier-group", 0)] {
        snapshot.groups.push(MultiplanGroup {
            id: group.to_owned(),
            multiplan_id: id.clone(),
            label: group.to_owned(),
            order,
        });
    }
    for (key, repository, group) in [
        ("GV-1", "repository-a", "current-group"),
        ("GV-2", "repository-b", "current-group"),
        ("GV-3", "repository-a", "earlier-group"),
    ] {
        snapshot.prs.push(MultiplanPr {
            id: key.to_lowercase(),
            multiplan_id: id.clone(),
            key: key.to_owned(),
            source: MultiplanPrSource::Local { branch_ref: format!("refs/heads/{key}") },
            repository_id: repository.to_owned(),
            repository: MultiplanRepository::unresolved(repository),
            repository_state: MultiplanRepositoryState::Available,
            group_id: group.to_owned(),
            title: key.to_owned(),
            stack_id: None,
            stack_position: None,
            status: MultiplanPrStatus::NotStarted,
            ci: MultiplanCiStatus::Green,
            live_state: None,
            content_hash: String::new(),
            steps: Vec::new(),
            verify_checks: Vec::new(),
            size: MultiplanSize::S,
            estimated_minutes: Some(5),
            updated_at_ms: 1,
        });
    }
    snapshot.multiplan.revision = 2;
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    store::save_multiplan_at_revision(&store, snapshot, 1).expect("save");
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
    let without_context = multiplan_json(directory.path(), &["next", &id]);
    assert_eq!(without_context["status"], "success", "{without_context}");
    let without_context = ranked_keys(&without_context);
    assert_eq!(without_context.len(), 3);
    assert_eq!(without_context[0].0, "GV-3");
    assert!(without_context.iter().all(|(_, cost)| *cost == 3));
    let with_context = multiplan_json(directory.path(), &["next", &id, "--current", "GV-1"]);
    assert_eq!(with_context["status"], "success", "{with_context}");
    let with_context = ranked_keys(&with_context);
    assert_eq!(with_context.len(), 3);
    assert_eq!(
        with_context,
        [("GV-1".to_owned(), 0), ("GV-2".to_owned(), 1), ("GV-3".to_owned(), 2)]
    );
    let shown = multiplan_json(directory.path(), &["show", &id, "--current", "GV-2"]);
    assert_eq!(shown["status"], "success", "{shown}");
    let shown = ranked_keys(&serde_json::json!({ "result": shown["result"]["next"] }));
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0], ("GV-2".to_owned(), 0));
    assert_eq!(shown[1], ("GV-1".to_owned(), 1));
}

#[tokio::test]
async fn multiplan_patch_refresh_and_history_round_trip_without_a_stack() {
    let directory = tempfile::tempdir().expect("multiplan data directory");
    let git_repository = git2::Repository::init(directory.path()).expect("Git repository");
    let git_directory = git_repository.path().canonicalize().expect("canonical Git directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    store
        .upsert_repository(RepositoryRecord {
            id: RecordId::parse(REPOSITORY_ID).expect("repository ID"),
            canonical_git_dir: LocalDirectoryPath::parse(
                git_directory.to_str().expect("Git directory path"),
            )
            .expect("local directory"),
            display_name: "Fixture".to_owned(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("repository");
    store.close().await.expect("close store");
    let created = multiplan_json(directory.path(), &["create", "--title", "Plan"]);
    let id = created["result"]["snapshot"]["multiplan"]["id"].as_str().expect("id").to_owned();
    let ops = format!(
        r#"[
            {{"op":"addPr","key":"A-1","title":"First","repositoryId":"{REPOSITORY_ID}","branch":"a-1"}},
            {{"op":"addPr","key":"A-2","title":"Second","repositoryId":"{REPOSITORY_ID}","branch":"a-2"}},
            {{"op":"addStep","prKey":"A-1","label":"Build","selector":null}},
            {{"op":"addDependency","fromPrKey":"A-2","toPrKey":"A-1","kind":"production"}}
        ]"#
    );
    let patched = multiplan_json(
        directory.path(),
        &["patch", &id, "--ops", &ops, "--expected-revision", "1"],
    );
    assert_eq!(patched["result"]["snapshot"]["prs"].as_array().expect("prs").len(), 2);
    let revision = patched["result"]["snapshot"]["multiplan"]["revision"].as_i64().expect("rev");
    assert_eq!(revision, 2);
    let stale = multiplan_json(
        directory.path(),
        &["patch", &id, "--ops", &ops, "--expected-revision", "1"],
    );
    assert_eq!(stale["code"], "multiplan_revision_stale");
    let refreshed = multiplan_json(directory.path(), &["refresh", &id]);
    assert_eq!(refreshed["result"]["snapshot"]["prs"].as_array().expect("prs").len(), 2);
    let history = multiplan_json(directory.path(), &["history", &id]);
    assert_eq!(history["result"].as_array().expect("revisions").len(), 2);
    let first = multiplan_json(directory.path(), &["history", &id, "--revision", "1"]);
    assert_eq!(first["result"]["snapshot"]["prs"].as_array().expect("prs").len(), 0);
}

const SECOND_REPOSITORY_ID: &str = "22222222222222222222222222222222";
const PROVIDER_ACCOUNT: &str = "1";
const PASSING: &str = "success";
const FAILING: &str = "failure";
const UNMOVED_HEAD: char = 'a';
const MOVED_HEAD: char = 'b';
const FIRST_SYNC_AT: i64 = 10;
const SECOND_SYNC_AT: i64 = 20;

struct PlanRepository {
    id: &'static str,
    directory: &'static str,
    remote_id: &'static str,
    full_path: &'static str,
}

const PLAN_REPOSITORIES: [PlanRepository; 2] = [
    PlanRepository {
        id: REPOSITORY_ID,
        directory: "alpha",
        remote_id: "101",
        full_path: "acme/alpha",
    },
    PlanRepository {
        id: SECOND_REPOSITORY_ID,
        directory: "beta",
        remote_id: "102",
        full_path: "acme/beta",
    },
];

const PLAN_PRS: [(&str, usize, i32); 6] =
    [("A-1", 0, 1), ("A-2", 0, 2), ("A-3", 0, 3), ("B-1", 1, 4), ("B-2", 1, 5), ("B-3", 1, 6)];

const PLAN_DEPENDENCIES: [(&str, &str, &str); 5] = [
    ("A-1", "B-1", "production"),
    ("A-1", "A-2", "stack"),
    ("B-1", "A-3", "merge-first"),
    ("A-2", "B-2", "merge-first"),
    ("B-2", "B-3", "relates"),
];

fn branch_of(key: &str) -> String {
    key.to_lowercase()
}

async fn register_plan_repositories(data_dir: &std::path::Path, checkouts: &std::path::Path) {
    let store = store::open_app_sql_store(data_dir).expect("store");
    for repository in &PLAN_REPOSITORIES {
        let checkout =
            git2::Repository::init(checkouts.join(repository.directory)).expect("Git repository");
        let git_directory = checkout.path().canonicalize().expect("canonical Git directory");
        store
            .upsert_repository(RepositoryRecord {
                id: RecordId::parse(repository.id).expect("repository ID"),
                canonical_git_dir: LocalDirectoryPath::parse(
                    git_directory.to_str().expect("Git directory path"),
                )
                .expect("local directory"),
                display_name: repository.directory.to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            })
            .await
            .expect("repository");
    }
    store.close().await.expect("close store");
}

async fn sync_provider(
    data_dir: &std::path::Path,
    started_at: i64,
    observe: impl Fn(&str) -> (store::PullRequestState, &'static str, char),
) {
    let store = store::open_app_sql_store(data_dir).expect("store");
    for (index, repository) in PLAN_REPOSITORIES.iter().enumerate() {
        let registered = store
            .register_pull_request_cache(common::github_cache_registration(
                PROVIDER_ACCOUNT,
                repository.remote_id,
                repository.full_path,
            ))
            .await
            .expect("provider repository");
        let observations: Vec<_> = PLAN_PRS
            .iter()
            .filter(|(_, owner, _)| *owner == index)
            .map(|(key, _, number)| {
                let (state, ci, head) = observe(key);
                let mut facts = store::PullRequestFacts {
                    ci_status: Some(ci.to_owned()),
                    head_ref_name: Some(branch_of(key)),
                    ..Default::default()
                };
                facts.presence.ci_status = true;
                facts.presence.head_ref_name = true;
                common::pull_request_observation(*number, state, head, facts)
            })
            .collect();
        assert!(!observations.is_empty(), "{}", repository.full_path);
        common::ingest_pull_requests(&store, &registered, observations, started_at).await;
    }
    store.close().await.expect("close store");
}

fn plan_ops() -> String {
    let mut ops = Vec::new();
    for (key, owner, _) in PLAN_PRS {
        let repository = &PLAN_REPOSITORIES[owner];
        let branch = branch_of(key);
        ops.push(serde_json::json!({
            "op": "addPr",
            "key": key,
            "title": key,
            "repositoryId": repository.id,
            "branch": branch,
        }));
        ops.push(serde_json::json!({
            "op": "addStep",
            "prKey": key,
            "label": format!("Deliver {key}"),
            "selector": {
                "repository": repository.full_path,
                "matcher": { "kind": "headRef", "pattern": branch },
            },
        }));
    }
    ops.extend(PLAN_DEPENDENCIES.map(|(from, to, kind)| {
        serde_json::json!({
            "op": "addDependency",
            "fromPrKey": from,
            "toPrKey": to,
            "kind": kind,
        })
    }));
    serde_json::Value::Array(ops).to_string()
}

fn plan_snapshot(reply: &serde_json::Value) -> MultiplanSnapshot {
    assert_eq!(reply["status"], "success", "{reply}");
    serde_json::from_value(reply["result"]["snapshot"].clone()).expect("multiplan snapshot")
}

fn plan_pr<'a>(snapshot: &'a MultiplanSnapshot, key: &str) -> &'a MultiplanPr {
    snapshot.prs.iter().find(|pr| pr.key == key).expect("planned pull request")
}

fn assert_plan_shape(snapshot: &MultiplanSnapshot, revision: i64) {
    assert_eq!(snapshot.multiplan.revision, revision);
    assert_eq!(snapshot.prs.len(), PLAN_PRS.len());
    assert_eq!(snapshot.prs.iter().map(|pr| pr.steps.len()).sum::<usize>(), PLAN_PRS.len());
}

fn assert_readiness(snapshot: &MultiplanSnapshot, expected: &[(&str, &[&str], bool)]) {
    assert_eq!(expected.len(), snapshot.prs.len());
    for (key, waits_on, waiting_on_checks) in expected {
        let mut waiting_on_pr_ids: Vec<String> =
            waits_on.iter().map(|other| plan_pr(snapshot, other).id.clone()).collect();
        waiting_on_pr_ids.sort();
        let expected_state = if waiting_on_pr_ids.is_empty() && !waiting_on_checks {
            MultiplanBuildState::Ready
        } else {
            MultiplanBuildState::Queued { waiting_on_pr_ids, waiting_on_checks: *waiting_on_checks }
        };
        let actual =
            workspace_runtime::multiplan::build_state(snapshot, &plan_pr(snapshot, key).id)
                .expect("build state");
        assert_eq!(actual, expected_state, "{key}");
    }
}

#[tokio::test]
async fn multiplan_of_six_pull_requests_across_two_repositories_stays_correct() {
    let directory = tempfile::tempdir().expect("multiplan data directory");
    let checkouts = tempfile::tempdir().expect("checkout directory");
    let data_dir = directory.path();
    register_plan_repositories(data_dir, checkouts.path()).await;
    sync_provider(data_dir, FIRST_SYNC_AT, |_| {
        (store::PullRequestState::Open, PASSING, UNMOVED_HEAD)
    })
    .await;

    let created = multiplan_json(data_dir, &["create", "--title", "Plan"]);
    let id = created["result"]["snapshot"]["multiplan"]["id"].as_str().expect("id").to_owned();
    let patched = plan_snapshot(&multiplan_json(
        data_dir,
        &["patch", &id, "--ops", &plan_ops(), "--expected-revision", "1"],
    ));
    assert_plan_shape(&patched, 2);
    assert_eq!(patched.dependencies.len(), PLAN_DEPENDENCIES.len());

    let first = plan_snapshot(&multiplan_json(data_dir, &["refresh", &id]));
    assert_plan_shape(&first, 3);
    assert!(
        first.prs.iter().all(|pr| matches!(pr.source, MultiplanPrSource::Provider { .. })),
        "{:?}",
        first.prs
    );
    assert_readiness(
        &first,
        &[
            ("A-1", &[], false),
            ("A-2", &["A-1"], false),
            ("A-3", &["B-1"], false),
            ("B-1", &["A-1"], false),
            ("B-2", &["A-2"], false),
            ("B-3", &[], false),
        ],
    );

    let replaced_step = plan_pr(&first, "B-3").steps[0].id.clone();
    let edit = serde_json::json!([
        { "op": "removeStep", "prKey": "B-3", "stepId": replaced_step },
        { "op": "addStep", "prKey": "B-3", "label": "Ship by hand", "selector": null },
        { "op": "addDependency", "fromPrKey": "A-3", "toPrKey": "B-3", "kind": "production" },
    ])
    .to_string();
    let edited = plan_snapshot(&multiplan_json(
        data_dir,
        &["patch", &id, "--ops", &edit, "--expected-revision", "3"],
    ));
    assert_plan_shape(&edited, 4);

    sync_provider(data_dir, SECOND_SYNC_AT, |key| match key {
        "A-1" => (store::PullRequestState::Merged, PASSING, UNMOVED_HEAD),
        "A-2" => (store::PullRequestState::Open, PASSING, MOVED_HEAD),
        "B-1" => (store::PullRequestState::Open, FAILING, UNMOVED_HEAD),
        _ => (store::PullRequestState::Open, PASSING, UNMOVED_HEAD),
    })
    .await;

    let second = plan_snapshot(&multiplan_json(data_dir, &["refresh", &id]));
    assert_plan_shape(&second, 5);
    assert_eq!(plan_pr(&second, "A-1").status, MultiplanPrStatus::Merged);
    assert_eq!(plan_pr(&second, "B-1").ci, MultiplanCiStatus::Red);
    assert_eq!(plan_pr(&second, "A-2").ci, MultiplanCiStatus::Unknown);
    assert_readiness(
        &second,
        &[
            ("A-1", &[], false),
            ("A-2", &[], false),
            ("A-3", &["B-1"], false),
            ("B-1", &[], true),
            ("B-2", &["A-2"], false),
            ("B-3", &["A-3"], false),
        ],
    );
    let labels: Vec<&str> =
        plan_pr(&second, "B-3").steps.iter().map(|step| step.label.as_str()).collect();
    assert_eq!(labels, ["Ship by hand"]);
    assert_eq!(second.dependencies.len(), PLAN_DEPENDENCIES.len() + 1);
    let manual_from = &plan_pr(&second, "A-3").id;
    let manual_to = &plan_pr(&second, "B-3").id;
    assert!(second.dependencies.iter().any(|edge| {
        edge.from_pr_id == *manual_from
            && edge.to_pr_id == *manual_to
            && edge.kind == MultiplanDependencyKind::Production
    }));

    let stale =
        multiplan_json(data_dir, &["patch", &id, "--ops", &edit, "--expected-revision", "4"]);
    assert_eq!(stale["code"], "multiplan_revision_stale", "{stale}");
    let history = multiplan_json(data_dir, &["history", &id]);
    assert_eq!(history["result"], serde_json::json!([1, 2, 3, 4, 5]), "{history}");
    let before_merge =
        plan_snapshot(&multiplan_json(data_dir, &["history", &id, "--revision", "3"]));
    assert_eq!(plan_pr(&before_merge, "A-1").status, MultiplanPrStatus::WaitsYou);
    let after_merge =
        plan_snapshot(&multiplan_json(data_dir, &["history", &id, "--revision", "5"]));
    assert_eq!(plan_pr(&after_merge, "A-1").status, MultiplanPrStatus::Merged);
}
