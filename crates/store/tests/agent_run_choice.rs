use std::fs;

use shared_types::{RepositoryAgentChoice, RepositoryCommandOptions, RepositoryIdentity};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{
    confirm_fork_run, durable_engine_path, get_repository_agent_choice,
    get_repository_command_options, has_confirmed_fork_run, open_app_sql_store,
    put_repository_command_options, set_repository_agent_choice,
};

const COMMIT: &str = "abc123";
const SET_AT_MS: i64 = 10_000;

fn repository(root: &std::path::Path) -> std::path::PathBuf {
    let path = root.join("repo");
    fs::create_dir_all(&path).expect("create repository");
    path
}

fn canonical(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn a_stored_choice_and_fork_confirmation_round_trip() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);

    assert_eq!(get_repository_agent_choice(&store, &directory, &identity).expect("get"), None);
    assert!(!has_confirmed_fork_run(&store, &directory, &identity, COMMIT).expect("get"));

    set_repository_agent_choice(
        &store,
        &directory,
        &identity,
        RepositoryAgentChoice::OnThisComputer,
        SET_AT_MS,
    )
    .expect("set choice");
    confirm_fork_run(&store, &directory, &identity, COMMIT, SET_AT_MS).expect("confirm");

    assert_eq!(
        get_repository_agent_choice(&store, &directory, &identity).expect("get"),
        Some(RepositoryAgentChoice::OnThisComputer)
    );
    assert!(has_confirmed_fork_run(&store, &directory, &identity, COMMIT).expect("get"));
}

#[test]
fn a_replaced_repository_loses_its_choice_while_a_linked_worktree_keeps_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let directory = canonical(&repo);
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");

    set_repository_agent_choice(
        &store,
        &directory,
        &identity,
        RepositoryAgentChoice::InMicroVm,
        SET_AT_MS,
    )
    .expect("set choice");

    let linked_worktree_identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    assert_eq!(
        get_repository_agent_choice(&store, &directory, &linked_worktree_identity).expect("get"),
        Some(RepositoryAgentChoice::InMicroVm)
    );

    fs::rename(&repo, scratch.path().join("moved")).expect("move repository away");
    fs::create_dir_all(&repo).expect("replace repository");
    let replaced_identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    assert_ne!(replaced_identity, identity);
    assert_eq!(
        get_repository_agent_choice(&store, &directory, &replaced_identity).expect("get"),
        None
    );
}

#[test]
fn a_store_import_drops_choices_and_confirmations_but_keeps_other_records() {
    let source_root = tempfile::tempdir().expect("source scratch");
    let repo = repository(source_root.path());
    let directory = canonical(&repo);
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    {
        let store = open_app_sql_store(source_root.path()).expect("source store");
        set_repository_agent_choice(
            &store,
            &directory,
            &identity,
            RepositoryAgentChoice::NotAllowed,
            SET_AT_MS,
        )
        .expect("set choice");
        confirm_fork_run(&store, &directory, &identity, COMMIT, SET_AT_MS).expect("confirm");
        let kept_options = RepositoryCommandOptions { fetch_prune: true, ..Default::default() };
        put_repository_command_options(&store, &directory, kept_options)
            .expect("set command options");
    }

    let export_path = source_root.path().join("export.gvstore");
    let source_engine_path = durable_engine_path(source_root.path());
    let engine = Engine::open(&source_engine_path, DEFAULT_COMMIT_LIMITS).expect("open source");
    engine.export(&export_path).expect("export");
    engine.close().expect("close source");

    let destination_root = tempfile::tempdir().expect("destination scratch");
    let destination_engine_path = durable_engine_path(destination_root.path());
    fs::create_dir_all(destination_root.path()).expect("destination dir");
    Engine::import(&export_path, &destination_engine_path).expect("import");

    let destination = open_app_sql_store(destination_root.path()).expect("destination store");
    assert_eq!(
        get_repository_agent_choice(&destination, &directory, &identity).expect("get"),
        None
    );
    assert!(!has_confirmed_fork_run(&destination, &directory, &identity, COMMIT).expect("get"));
    let kept_options = RepositoryCommandOptions { fetch_prune: true, ..Default::default() };
    assert_eq!(
        get_repository_command_options(&destination, &directory).expect("get"),
        kept_options
    );
}
