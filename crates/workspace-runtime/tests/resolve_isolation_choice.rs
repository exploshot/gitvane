use std::fs;
use std::path::Path;

use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::{RepositoryAgentChoice, RepositoryIdentity};
use store::{
    AgentRunRecord, get_repository_agent_choice, open_app_sql_store, set_repository_agent_choice,
};
use workspace_runtime::agent_runs::resolve_repository_choice;

const SET_AT_MS: i64 = 10_000;

fn repository(root: &Path) -> std::path::PathBuf {
    let path = root.join("repo");
    fs::create_dir_all(&path).expect("create repository");
    path
}

fn canonical(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn minimal_run(repository_id: &str, seed: u8, isolation: IsolationClass) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: repository_id.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: isolation,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: SET_AT_MS,
            updated_at_ms: SET_AT_MS,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: format!("task-{seed}"),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

#[test]
fn no_choice_and_no_history_waits_for_a_choice() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());

    let error = resolve_repository_choice(&store, &repo).expect_err("choice required");
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } }));
}

#[test]
fn not_allowed_choice_refuses_every_start() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);
    set_repository_agent_choice(
        &store,
        &directory,
        &identity,
        RepositoryAgentChoice::NotAllowed,
        SET_AT_MS,
    )
    .expect("set choice");

    let error = resolve_repository_choice(&store, &repo).expect_err("not allowed");
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::RunsNotAllowed { .. } }));
}

#[test]
fn on_this_computer_resolves_to_host() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);
    set_repository_agent_choice(
        &store,
        &directory,
        &identity,
        RepositoryAgentChoice::OnThisComputer,
        SET_AT_MS,
    )
    .expect("set choice");

    assert_eq!(resolve_repository_choice(&store, &repo).expect("resolve"), IsolationClass::Host);
}

#[test]
fn in_a_micro_vm_resolves_to_micro_vm() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);
    set_repository_agent_choice(
        &store,
        &directory,
        &identity,
        RepositoryAgentChoice::InMicroVm,
        SET_AT_MS,
    )
    .expect("set choice");

    assert_eq!(resolve_repository_choice(&store, &repo).expect("resolve"), IsolationClass::MicroVm);
}

#[tokio::test]
async fn an_earlier_micro_vm_run_counts_as_in_a_micro_vm_and_is_saved() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);
    store
        .insert_agent_run(minimal_run(&directory, 1, IsolationClass::MicroVm))
        .await
        .expect("insert earlier microVM run");

    assert_eq!(resolve_repository_choice(&store, &repo).expect("resolve"), IsolationClass::MicroVm);
    assert_eq!(
        get_repository_agent_choice(&store, &directory, &identity).expect("saved choice"),
        Some(RepositoryAgentChoice::InMicroVm)
    );
}

#[tokio::test]
async fn an_earlier_host_run_does_not_default_to_micro_vm() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let directory = canonical(&repo);
    store
        .insert_agent_run(minimal_run(&directory, 1, IsolationClass::Host))
        .await
        .expect("insert earlier host run");

    let error = resolve_repository_choice(&store, &repo).expect_err("choice still required");
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } }));
}
