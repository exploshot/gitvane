mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::ProviderHost;

use crate::sql_support::{open_in, revert_through, scratch, seeded_id};

const GIT_HOST_VERSION: &str = "00000000000011";
const API_HOST: &str = "api.github.com";
const MIXED_CASE_API_HOST: &str = "API.GitHub.com";
const GIT_HOST: &str = "github.com";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const FIRST_ACCOUNT_SEED: &str = "c3";
const SECOND_ACCOUNT_SEED: &str = "c4";
const LEGACY_ROWS: usize = 2;

fn insert_legacy_account(connection: &mut SqliteConnection, seed: &str, host: &str, remote: &str) {
    let id = seeded_id(seed);
    diesel::sql_query(format!(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
         VALUES ('{}', 'github', 'cloud', '{host}', '{remote}', '{CREDENTIAL}')",
        id.as_str()
    ))
    .execute(connection)
    .expect("legacy provider account inserted");
}

fn hosts_in_order(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::provider_account::dsl;

    dsl::provider_account
        .order(dsl::remote_account_id.asc())
        .select(dsl::host)
        .load::<String>(connection)
        .expect("stored hosts")
}

// see NGG-344: rows written before the fix carry the API origin host, which the
// resolver can never match against a git remote host.
#[test]
fn upgrading_past_the_git_host_migration_rewrites_github_cloud_api_hosts() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, GIT_HOST_VERSION);

    insert_legacy_account(&mut connection, FIRST_ACCOUNT_SEED, API_HOST, "4711");
    insert_legacy_account(&mut connection, SECOND_ACCOUNT_SEED, MIXED_CASE_API_HOST, "4712");
    let before = hosts_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_ROWS, "the migration must have legacy rows to rewrite");
    assert!(
        before.iter().all(|host| host != GIT_HOST),
        "no legacy row may already carry the git host, or the rewrite proves nothing"
    );
    assert!(
        before.iter().any(|host| *host != host.to_ascii_lowercase()),
        "the table must exercise the case-normalizing statement"
    );

    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    let after = hosts_in_order(&mut connection);
    assert_eq!(after.len(), LEGACY_ROWS);
    assert!(after.iter().all(|host| host == GIT_HOST), "rewritten hosts: {after:?}");

    let resolvable = store::find_provider_accounts_by_host(
        &mut connection,
        &ProviderHost::parse(GIT_HOST).expect("git host"),
    )
    .expect("provider account lookup by host");
    assert_eq!(resolvable.len(), LEGACY_ROWS, "both accounts must now resolve from a git remote");
}

#[test]
fn reverting_the_git_host_migration_restores_the_api_host() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, GIT_HOST_VERSION);
    insert_legacy_account(&mut connection, FIRST_ACCOUNT_SEED, GIT_HOST, "4711");
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");
    assert_eq!(hosts_in_order(&mut connection), vec![GIT_HOST.to_string()]);

    revert_through(&mut connection, GIT_HOST_VERSION);
    assert_eq!(hosts_in_order(&mut connection), vec![API_HOST.to_string()]);
}
