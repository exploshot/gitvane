use diesel_migrations::MigrationHarness;
use shared_types::{PullPolicy, RepositoryCommandOptions};
use store::{MIGRATIONS, get_repository_command_options, put_repository_command_options};

use crate::sql_support::{open_in, revert_after, scratch, user_table_names};

const OPTIONS_TABLE: &str = "repository_command_options";
const OPTIONS_VERSION: &str = "00000000000130";
const REPOSITORY_A: &str = "/repo/a/.git";
const REPOSITORY_B: &str = "/repo/b/.git";
const REMOTE_ORIGIN: &str = "origin";
const REMOTE_UPSTREAM: &str = "upstream";

fn rebase_with_remotes() -> RepositoryCommandOptions {
    RepositoryCommandOptions {
        fetch_remote: Some(REMOTE_ORIGIN.to_owned()),
        fetch_prune: true,
        fetch_tags: false,
        pull_policy: PullPolicy::Rebase,
        push_remote: Some(REMOTE_UPSTREAM.to_owned()),
    }
}

fn merge_without_remotes() -> RepositoryCommandOptions {
    RepositoryCommandOptions {
        fetch_remote: None,
        fetch_prune: false,
        fetch_tags: true,
        pull_policy: PullPolicy::Merge,
        push_remote: None,
    }
}

#[test]
fn command_options_migration_is_additive_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    assert!(before.iter().any(|name| name == OPTIONS_TABLE));

    revert_after(&mut connection, OPTIONS_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert options migration");
    assert_eq!(reverted.to_string(), OPTIONS_VERSION);
    let without_table = user_table_names(&mut connection);
    assert!(!without_table.is_empty());
    assert!(!without_table.iter().any(|name| name == OPTIONS_TABLE));

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply options migration");
    assert_eq!(applied.to_string(), OPTIONS_VERSION);
    assert_eq!(user_table_names(&mut connection), before);
}

#[test]
fn unknown_repository_reads_the_typed_default_options() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    let defaults = get_repository_command_options(&store, REPOSITORY_A).expect("default");
    assert_eq!(defaults, RepositoryCommandOptions::default());
    assert_eq!(defaults.fetch_remote, None);
    assert_eq!(defaults.push_remote, None);
    assert_eq!(defaults.pull_policy, PullPolicy::FastForwardOnly);
    assert!(defaults.fetch_tags);
    assert!(!defaults.fetch_prune);
}

#[test]
fn saved_options_round_trip_across_a_reopen_for_every_pull_policy() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    let policies = [PullPolicy::FastForwardOnly, PullPolicy::Merge, PullPolicy::Rebase];
    assert_eq!(policies.len(), 3);
    for policy in policies {
        let options = RepositoryCommandOptions { pull_policy: policy, ..rebase_with_remotes() };
        assert_eq!(
            put_repository_command_options(&store, REPOSITORY_A, options.clone()).expect("save"),
            options
        );
        assert_eq!(get_repository_command_options(&store, REPOSITORY_A).expect("reload"), options);
    }
    let last = rebase_with_remotes();
    put_repository_command_options(&store, REPOSITORY_A, last.clone()).expect("save last");
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");

    let reopened = store::open_app_sql_store(directory.path()).expect("reopen store");
    assert_eq!(get_repository_command_options(&reopened, REPOSITORY_A).expect("persisted"), last);
}

#[test]
fn saving_again_replaces_the_previous_options_and_clears_remotes() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    put_repository_command_options(&store, REPOSITORY_A, rebase_with_remotes()).expect("first");
    put_repository_command_options(&store, REPOSITORY_A, merge_without_remotes()).expect("second");
    assert_eq!(
        get_repository_command_options(&store, REPOSITORY_A).expect("reload"),
        merge_without_remotes()
    );
}

#[test]
fn options_are_isolated_per_repository_identity() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    put_repository_command_options(&store, REPOSITORY_A, rebase_with_remotes()).expect("save a");
    assert_eq!(
        get_repository_command_options(&store, REPOSITORY_B).expect("b stays default"),
        RepositoryCommandOptions::default()
    );
    put_repository_command_options(&store, REPOSITORY_B, merge_without_remotes()).expect("save b");
    assert_eq!(
        get_repository_command_options(&store, REPOSITORY_A).expect("a unchanged"),
        rebase_with_remotes()
    );
    assert_eq!(
        get_repository_command_options(&store, REPOSITORY_B).expect("b saved"),
        merge_without_remotes()
    );
}
