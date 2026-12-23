use std::fs;
use std::path::Path;
use std::sync::Arc;

use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::{RepositoryAgentChoice, RepositoryIdentity};
use store::{
    AgentRunRecord, get_repository_agent_choice, open_app_sql_store, set_repository_agent_choice,
};
use workspace_runtime::agent_runs::{
    confirm_fork_commit, is_commit_confirmed_or_own, resolve_repository_choice,
    set_repository_choice,
};
use workspace_runtime::local_checks::repository_check_guest;

const SET_AT_MS: i64 = 10_000;
const OWN_REMOTE: &str = "origin";
const OWN_BRANCH: &str = "refs/remotes/origin/main";
const WORK_BRANCH: &str = "refs/heads/work";
const HEAD: &str = "HEAD";
const PULL_REQUEST_FETCH: &str = "+refs/pull/*/head:refs/remotes/origin/pr/*";
const FOREIGN_REFS: [&str; 3] =
    ["refs/remotes/fork/main", "refs/remotes/origin/pr/7", "refs/remotes/bundle/main"];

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
async fn a_new_clone_at_a_path_set_to_not_allowed_needs_a_choice() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);
    store
        .insert_agent_run(minimal_run(&directory, 1, IsolationClass::MicroVm))
        .await
        .expect("insert earlier microVM run");
    set_repository_agent_choice(
        &store,
        &directory,
        &identity,
        RepositoryAgentChoice::NotAllowed,
        1,
    )
    .expect("not allowed");
    std::fs::rename(&repo, scratch.path().join("deleted")).expect("repository gone");
    assert_eq!(repository(scratch.path()), repo);

    let error = resolve_repository_choice(&store, &repo).expect_err("choice required");
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } }));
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

#[test]
fn checks_on_this_computer_ask_for_commits_from_outside() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let (_directory, repository) = git_fixtures::repository();
    let path = repository.workdir().expect("checkout").to_str().expect("UTF-8 path").to_owned();
    let common = repository.commondir().canonicalize().expect("common directory");
    let signature = git_fixtures::test_signature();
    let commit = |reference: Option<&str>, parents: &[git2::Oid], body: &str| {
        let files = [("tracked", body)];
        git_fixtures::commit_blob_tree(&repository, reference, parents, &files, body, &signature)
    };
    let published = commit(None, &[], "published");
    let foreign = commit(None, &[published], "foreign");
    for remote in [OWN_REMOTE, "fork"] {
        repository.remote(remote, "https://example.invalid/repository.git").expect("remote");
    }
    repository.remote_add_fetch(OWN_REMOTE, PULL_REQUEST_FETCH).expect("pull request line");
    let point = |reference: &str, target: git2::Oid| {
        repository.reference(reference, target, true, "fixture").expect("reference");
    };
    point(OWN_BRANCH, published);
    let no_micro_vm = || panic!("a check on this computer looked for a microVM");

    assert!(matches!(
        repository_check_guest(&store, &common, no_micro_vm),
        Err(Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } })
    ));
    set_repository_choice(&store, &common, RepositoryAgentChoice::OnThisComputer).expect("choice");
    let guest = repository_check_guest(&store, &common, no_micro_vm).expect("guest").expect("host");
    let admit = |oid: git2::Oid| guest.admit_commit(&path, &oid.to_string());
    let assert_asks = |oid: git2::Oid, case: &str| {
        assert!(
            matches!(
                admit(oid),
                Err(Error::AgentRun {
                    reason: AgentRunError::ForkConfirmationRequired { head_commit, .. },
                }) if head_commit == oid.to_string()
            ),
            "{case}"
        );
    };
    admit(published).expect("published commit");
    let mut refused = 0;
    for reference in FOREIGN_REFS {
        point(reference, foreign);
        assert_asks(foreign, reference);
        refused += 1;
    }
    assert_eq!(refused, 3);

    point(WORK_BRANCH, published);
    repository.set_head(WORK_BRANCH).expect("work branch");
    let local = commit(Some(HEAD), &[published], "local");
    admit(local).expect("commit made in this checkout");
    assert_asks(commit(Some(HEAD), &[local, foreign], "merge"), "merge of a fork branch");
    point(WORK_BRANCH, foreign);
    assert_asks(commit(Some(HEAD), &[foreign], "on top"), "commit on top of a fork commit");
    point(WORK_BRANCH, foreign);
    let amended = repository
        .find_commit(foreign)
        .and_then(|commit| commit.amend(Some(HEAD), None, None, None, Some("amended"), None))
        .expect("amended fork commit");
    assert_asks(amended, "amended fork commit");
    confirm_fork_commit(&store, &common, &amended.to_string()).expect("confirmed commit");
    admit(amended).expect("confirmed commit runs");

    repository.remote_delete(OWN_REMOTE).expect("one remote left");
    admit(foreign).expect("commit on a branch of the only remote");
}

#[test]
fn a_flow_merge_must_not_vouch_for_an_unconfirmed_source() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let (_directory, repository) = git_fixtures::repository();
    let path = repository.workdir().expect("checkout").to_str().expect("UTF-8 path").to_owned();
    let common = repository.commondir().canonicalize().expect("common directory");
    let signature = git_fixtures::test_signature();
    let commit = |reference: Option<&str>, parents: &[git2::Oid], body: &str| {
        let files = [("tracked", body)];
        git_fixtures::commit_blob_tree(&repository, reference, parents, &files, body, &signature)
    };
    let published = commit(None, &[], "published");
    let foreign = commit(None, &[published], "foreign");
    repository.remote(OWN_REMOTE, "https://example.invalid/repository.git").expect("remote");
    repository.reference(OWN_BRANCH, published, true, "fixture").expect("own branch");
    let own = commit(Some(HEAD), &[published], "own");

    assert!(
        is_commit_confirmed_or_own(&store, &common, &path, &own.to_string())
            .expect("own commit is confirmed")
    );
    assert!(
        !is_commit_confirmed_or_own(&store, &common, &path, &foreign.to_string())
            .expect("unconfirmed fork commit is not vouched for")
    );
    confirm_fork_commit(&store, &common, &foreign.to_string()).expect("confirm fork commit");
    assert!(
        is_commit_confirmed_or_own(&store, &common, &path, &foreign.to_string())
            .expect("confirmed fork commit is now trusted")
    );
}
