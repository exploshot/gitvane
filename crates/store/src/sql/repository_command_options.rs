use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::{PullPolicy, RepositoryCommandOptions};

use crate::sql::error::map_backend_error;
use crate::sql::tables::REPOSITORY_COMMAND_OPTIONS_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const READ_OPERATION: &str = "get_repository_command_options";
const WRITE_OPERATION: &str = "put_repository_command_options";
const INVALID_PULL_POLICY: &str = "stored pull policy is not recognised";
const FAST_FORWARD_ONLY: &str = "fastForwardOnly";
const MERGE: &str = "merge";
const REBASE: &str = "rebase";

type OptionsRow = (Option<String>, bool, bool, String, Option<String>);

fn pull_policy_text(policy: PullPolicy) -> &'static str {
    match policy {
        PullPolicy::FastForwardOnly => FAST_FORWARD_ONLY,
        PullPolicy::Merge => MERGE,
        PullPolicy::Rebase => REBASE,
    }
}

fn pull_policy_from_text(text: &str) -> Result<PullPolicy> {
    match text {
        FAST_FORWARD_ONLY => Ok(PullPolicy::FastForwardOnly),
        MERGE => Ok(PullPolicy::Merge),
        REBASE => Ok(PullPolicy::Rebase),
        _ => Err(Error::Store {
            operation: READ_OPERATION,
            table: REPOSITORY_COMMAND_OPTIONS_TABLE.to_owned(),
            detail: INVALID_PULL_POLICY.to_owned(),
        }),
    }
}

pub fn get_repository_command_options(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositoryCommandOptions> {
    let identity = repository_identity.to_owned();
    let row: Option<OptionsRow> = store.read_blocking(move |connection| {
        use crate::sql::schema::repository_command_options::dsl as options;

        options::repository_command_options
            .find(&identity)
            .select((
                options::fetch_remote,
                options::fetch_prune,
                options::fetch_tags,
                options::pull_policy,
                options::push_remote,
            ))
            .first(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(READ_OPERATION, REPOSITORY_COMMAND_OPTIONS_TABLE, error)
            })
    })?;
    match row {
        Some((fetch_remote, fetch_prune, fetch_tags, pull_policy, push_remote)) => {
            Ok(RepositoryCommandOptions {
                fetch_remote,
                fetch_prune,
                fetch_tags,
                pull_policy: pull_policy_from_text(&pull_policy)?,
                push_remote,
            })
        }
        None => Ok(RepositoryCommandOptions::default()),
    }
}

pub fn put_repository_command_options(
    store: &SqlStore,
    repository_identity: &str,
    options_value: RepositoryCommandOptions,
) -> Result<RepositoryCommandOptions> {
    let identity = repository_identity.to_owned();
    store.write_blocking(
        payload_bytes_of(&(&identity, &options_value, &repository_identity))?,
        move |connection| {
            use crate::sql::schema::repository_command_options::dsl as options;

            let pull_policy = pull_policy_text(options_value.pull_policy);
            diesel::insert_into(options::repository_command_options)
                .values((
                    options::repository_identity.eq(&identity),
                    options::fetch_remote.eq(options_value.fetch_remote.as_deref()),
                    options::fetch_prune.eq(options_value.fetch_prune),
                    options::fetch_tags.eq(options_value.fetch_tags),
                    options::pull_policy.eq(pull_policy),
                    options::push_remote.eq(options_value.push_remote.as_deref()),
                ))
                .on_conflict(options::repository_identity)
                .do_update()
                .set((
                    options::fetch_remote.eq(options_value.fetch_remote.as_deref()),
                    options::fetch_prune.eq(options_value.fetch_prune),
                    options::fetch_tags.eq(options_value.fetch_tags),
                    options::pull_policy.eq(pull_policy),
                    options::push_remote.eq(options_value.push_remote.as_deref()),
                ))
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(WRITE_OPERATION, REPOSITORY_COMMAND_OPTIONS_TABLE, error)
                })?;
            Ok(options_value)
        },
    )
}
