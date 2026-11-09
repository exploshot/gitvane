use shared_types::{PullPolicy, RepositoryCommandOptions};
use store::{get_repository_command_options, put_repository_command_options};

use crate::sql_support::scratch;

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
