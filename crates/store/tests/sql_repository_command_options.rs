use shared_types::{PullPolicy, RepositoryCommandOptions};
use store::{get_repository_command_options, put_repository_command_options};

use crate::sql_support::scratch;

const REPOSITORY_A: &str = "/repo/a/.git";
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
