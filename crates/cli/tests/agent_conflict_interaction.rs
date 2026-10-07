use crate::common;
use serde_json::Value;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, RunGroupId,
    RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentProposal, ConflictResolution, ConflictResolutionChoice,
};
use std::path::Path;
use std::process::{Command, Output};
use store::AgentRunRecord;

const OPERATION_ID: &str = "missing-operation";
const BRANCH_NAME: &str = "feature/conflict";
const RUN_ID: &str = "09090909090909090909090909090909";
const HOST_UNAVAILABLE_CODE: &str = "agent_run_isolation_unavailable";
const CONFLICT_REFUSED_CODE: &str = "conflict_agent_refused";
const STACK_ID: &str = "conflict-stack";
const FEATURE_BRANCH: &str = "feature";
const SOURCE_CONTENT: &str = "trunk edit\n";
const NODE_CONTENT: &str = "node edit\n";
const RESOLVED_CONTENT: &str = "resolved\n";
const UNTRUSTED_PATH: &str = "../tracked.txt";
const RUN_GROUP: &str = "conflict-fixture";
const RUN_TASK: &str = "conflict-fixture";
const RUN_INSTRUCTIONS: &str = "fixture";
const RUN_CREATED_AT: i64 = 1;
const RUN_FIRST_STEP: u64 = 1;
const DISCARD_SEED: u8 = 81;
const UNTRUSTED_SEED: u8 = 82;
const ACCEPT_SEED: u8 = 83;

fn command(fixture: &common::Fixture, arguments: &[&str], json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(&fixture.path);
    if json {
        command.arg("--json");
    }
    command
        .args(["agent", "conflict"])
        .args(arguments)
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .output()
        .unwrap()
}

fn reply(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

fn stack_command(fixture: &common::Fixture, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .arg("stack")
        .args(arguments)
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .output()
        .unwrap()
}

async fn paused_fixture() -> (common::Fixture, String, ConflictAgentBundle) {
    let fixture = common::repository();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let trunk_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(FEATURE_BRANCH, &trunk_commit, false).unwrap();
    let base_tree = trunk_commit.tree().unwrap();
    let feature_blob = fixture.repo.blob(NODE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&base_tree)).unwrap();
    builder.insert(common::TRACKED, feature_blob, 0o100644).unwrap();
    let feature_tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let feature_ref = format!("refs/heads/{FEATURE_BRANCH}");
    let feature_tip = fixture
        .repo
        .commit(
            Some(&feature_ref),
            &signature,
            &signature,
            RUN_TASK,
            &feature_tree,
            &[&trunk_commit],
        )
        .unwrap();
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let payload = serde_json::json!({
        "id": STACK_ID,
        "repositoryIdentity": identity.to_str().unwrap(),
        "trunkBranch": trunk_branch,
        "schemaVersion": shared_types::STACK_SCHEMA_VERSION,
        "provenance": { "kind": "native" },
        "nodes": [{
            "branchName": FEATURE_BRANCH,
            "tipOid": feature_tip.to_string(),
            "providerBinding": null,
        }],
        "edges": [{
            "childBranch": FEATURE_BRANCH,
            "parentBranch": trunk_branch,
            "forkOid": fixture.head.to_string(),
            "primary": true,
        }],
        "nativeChainOverrides": [],
    })
    .to_string();
    drop(feature_tree);
    drop(builder);
    drop(base_tree);
    drop(trunk_commit);
    let created = stack_command(&fixture, &["create", "--payload", &payload]);
    assert!(created.status.success(), "{}", reply(&created));
    std::fs::write(fixture.path.join(common::TRACKED), SOURCE_CONTENT).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let trunk_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, RUN_TASK, &trunk_tree, &[&parent])
        .unwrap();
    drop(parent);
    drop(trunk_tree);
    drop(index);
    let restacked = stack_command(&fixture, &["restack", STACK_ID]);
    assert!(!restacked.status.success());
    assert_eq!(reply(&restacked)["code"], "stack_restack_conflict");
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    let operations = gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
    )
    .await
    .unwrap();
    assert_eq!(operations.len(), 1);
    let operation_id = operations[0].id.as_str().to_owned();
    drop(store);
    let bundle_output = command(&fixture, &["bundle", &operation_id, FEATURE_BRANCH], true);
    assert!(bundle_output.status.success(), "{}", reply(&bundle_output));
    let bundle: ConflictAgentBundle =
        serde_json::from_value(reply(&bundle_output)["result"].clone()).unwrap();
    assert_eq!(bundle.paths().len(), 1);
    (fixture, operation_id, bundle)
}

async fn recorded_proposal(
    fixture: &common::Fixture,
    bundle: &ConflictAgentBundle,
    seed: u8,
    resolution_path: &str,
) -> AgentRunId {
    let root = fixture.temp.path().join("app-data");
    let store = store::open_app_sql_store(&root).unwrap();
    let run_id = AgentRunId::from_bytes([seed; 16]);
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let repository_id = identity.to_str().unwrap().to_owned();
    let input =
        AgentRunInput::new(BoundedText::new(RUN_INSTRUCTIONS.to_owned()).unwrap(), Vec::new())
            .unwrap()
            .with_conflict_bundle(bundle.clone());
    let mut record = AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(RUN_GROUP.to_owned()).unwrap(),
            repository_id: repository_id.clone(),
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Conflict,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: RUN_CREATED_AT,
            updated_at_ms: RUN_CREATED_AT,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: RUN_TASK.to_owned(),
        input: Some(input),
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    };
    store.insert_agent_run(record.clone()).await.unwrap();
    for (state, kind) in [
        (RunState::Preparing, RunStepKind::Admission),
        (RunState::Running, RunStepKind::RunnerStart),
        (RunState::Completed, RunStepKind::GuestExit),
    ] {
        let mut next = record.clone();
        next.run.state = state;
        next.run.revision += 1;
        next.run.updated_at_ms += 1;
        if state == RunState::Completed {
            next.ended_at_ms = Some(next.run.updated_at_ms);
        }
        let step = shared_types::agent_runtime::AgentRunStep {
            run_id,
            sequence: RUN_FIRST_STEP + next.run.revision,
            event_sequence: 0,
            attempt: next.run.attempt,
            revision: next.run.revision,
            run_state: state,
            kind,
            state: RunStepState::Succeeded,
            started_at_ms: next.run.updated_at_ms,
            finished_at_ms: Some(next.run.updated_at_ms),
            failure: None,
        };
        store.transition_agent_run(run_id, record.run.revision, next.clone(), step).await.unwrap();
        record = next;
    }
    store::record_conflict_agent_run(&store, repository_id.clone(), run_id, bundle.clone())
        .await
        .unwrap();
    let proposal = ConflictAgentProposal {
        node: bundle.node().clone(),
        resolutions: vec![ConflictResolution {
            path: resolution_path.to_owned(),
            choice: ConflictResolutionChoice::Merged {
                content: RESOLVED_CONTENT.as_bytes().to_vec(),
            },
        }],
    };
    store::save_conflict_agent_draft(&store, repository_id, run_id, bundle.clone(), proposal)
        .await
        .unwrap();
    run_id
}

#[test]
fn conflict_available_returns_typed_unavailable_lane() {
    let fixture = common::repository();
    let output = command(&fixture, &["available"], true);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let body = reply(&output);
    assert_eq!(body["command"], "agent.conflict.available");
    assert!(body["result"].is_null());
    assert!(!fixture.temp.path().join("app-data").exists());
}

#[test]
fn conflict_available_reads_shared_provider_snapshot_for_persistent_host() {
    let source = include_str!("../src/commands/agent_conflict.rs");
    assert!(source.contains("services.conflict_model_family()?"));
    assert!(source.contains("model_providers::snapshot_with_probe("));
    assert!(source.contains("conflict_agent::eligible_conflict_lane(&snapshot, &family)"));
    assert!(source.contains("Some(services) => available_lane(services).await?"));
}

#[test]
fn conflict_dispatch_refuses_without_persistent_host_and_preserves_checkout() {
    let fixture = common::repository();
    let tracked = fixture.path.join(common::TRACKED);
    let original = std::fs::read(&tracked).unwrap();
    let arguments = ["dispatch", OPERATION_ID, BRANCH_NAME, "account", "model"];
    let json = command(&fixture, &arguments, true);
    assert!(!json.status.success());
    let body = reply(&json);
    assert_eq!(body["code"], HOST_UNAVAILABLE_CODE);
    assert_eq!(body["class"], "refused");
    let human = command(&fixture, &arguments, false);
    assert!(!human.status.success());
    assert!(String::from_utf8_lossy(&human.stderr).contains("persistent conflict agent run host"));
    assert_eq!(std::fs::read(&tracked).unwrap(), original);
    assert!(!fixture.temp.path().join("app-data").exists());
}

#[test]
fn conflict_accept_requires_explicit_acceptance_before_checkout_mutation() {
    let fixture = common::repository();
    let tracked = fixture.path.join(common::TRACKED);
    let original = std::fs::read(&tracked).unwrap();
    let output = command(&fixture, &["accept", OPERATION_ID, BRANCH_NAME, RUN_ID], true);
    assert!(!output.status.success());
    let body = reply(&output);
    assert_eq!(body["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(body["class"], "refused");
    assert_eq!(std::fs::read(&tracked).unwrap(), original);
}

#[test]
fn conflict_bundle_missing_operation_reports_typed_unavailable_state() {
    let fixture = common::repository();
    let output = command(&fixture, &["bundle", OPERATION_ID, BRANCH_NAME], true);
    assert!(!output.status.success());
    let body = reply(&output);
    assert_eq!(body["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(body["class"], "refused");
}

#[tokio::test]
async fn paused_conflict_draft_discard_and_accept_keep_agent_output_out_of_active_checkout() {
    let (fixture, operation_id, bundle) = paused_fixture().await;
    let source = fixture.path.join(common::TRACKED);
    let original = std::fs::read(&source).unwrap();
    let discarded = recorded_proposal(&fixture, &bundle, DISCARD_SEED, common::TRACKED).await;
    let draft = command(&fixture, &["draft", &operation_id, FEATURE_BRANCH], true);
    assert!(draft.status.success(), "{}", reply(&draft));
    assert_eq!(reply(&draft)["result"]["runId"], discarded.to_hex());
    let discarded_id = discarded.to_hex();
    let proposal =
        command(&fixture, &["proposal", &operation_id, FEATURE_BRANCH, &discarded_id], true);
    assert!(proposal.status.success(), "{}", reply(&proposal));
    assert_eq!(reply(&proposal)["result"]["resolutions"][0]["path"], common::TRACKED);
    let discard =
        command(&fixture, &["discard", &operation_id, FEATURE_BRANCH, &discarded_id], true);
    assert!(discard.status.success(), "{}", reply(&discard));
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    assert!(store::get_conflict_agent_draft(&store, discarded).await.unwrap().is_none());
    drop(store);
    assert_eq!(std::fs::read(&source).unwrap(), original);

    let untrusted = recorded_proposal(&fixture, &bundle, UNTRUSTED_SEED, UNTRUSTED_PATH).await;
    let untrusted_id = untrusted.to_hex();
    let refused = command(
        &fixture,
        &["accept", &operation_id, FEATURE_BRANCH, &untrusted_id, "--accepted"],
        true,
    );
    assert!(!refused.status.success());
    assert_eq!(reply(&refused)["code"], CONFLICT_REFUSED_CODE);
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    assert!(store::get_conflict_agent_draft(&store, untrusted).await.unwrap().is_some());
    drop(store);

    let accepted = recorded_proposal(&fixture, &bundle, ACCEPT_SEED, common::TRACKED).await;
    let accepted_id = accepted.to_hex();
    let accepted_output = command(
        &fixture,
        &["accept", &operation_id, FEATURE_BRANCH, &accepted_id, "--accepted"],
        true,
    );
    assert!(accepted_output.status.success(), "{}", reply(&accepted_output));
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let store = store::open_app_sql_store(&fixture.temp.path().join("app-data")).unwrap();
    assert!(store::get_conflict_agent_draft(&store, accepted).await.unwrap().is_none());
    let operation = gitvane_core::stack_commands::get_stack_operation_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap(),
        operation_id,
    )
    .await
    .unwrap();
    let shared_types::StackOperationState::Paused { pauses } = operation.state else {
        panic!("expected paused operation");
    };
    assert_eq!(pauses.len(), 1);
    assert_eq!(
        std::fs::read(Path::new(&pauses[0].worktree_path).join(common::TRACKED)).unwrap(),
        RESOLVED_CONTENT.as_bytes()
    );
}
