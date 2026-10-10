use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{MIGRATIONS, ProviderAccountRegistration, RecordId, StoredProviderKind};

use crate::sql_support::{open_in, provider_account, revert_after, scratch, seeded_id};

const PREVIOUS_VERSION: &str = "00000000000057";
const ORIGIN_VERSION: &str = "00000000000058";
const ACCOUNT_HOST: &str = "github.com";
const DEFAULT_ORIGIN: &str = "https://github.com:443";
const PORT_ORIGIN: &str = "https://github.com:8443";
const PATH_ORIGIN: &str = "https://github.com:443/enterprise";
const REMOTE_ACCOUNT_ID: &str = "4711";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const LEGACY_ACCOUNT_SEED: &str = "c3";
const LEGACY_REPOSITORY_SEED: &str = "c4";
const EXPECTED_ACCOUNT_ROWS: usize = 3;

#[derive(QueryableByName)]
struct HistoricalRepositoryOwner {
    #[diesel(sql_type = diesel::sql_types::Text)]
    provider_account_id: String,
}

#[test]
fn origin_migration_backfills_and_preserves_legacy_account_identity() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_VERSION);
    let id = seeded_id(LEGACY_ACCOUNT_SEED);
    let repository_id = seeded_id(LEGACY_REPOSITORY_SEED);
    diesel::sql_query(format!(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
         VALUES ('{}', 'github', 'cloud', '{ACCOUNT_HOST}', '{REMOTE_ACCOUNT_ID}', '{CREDENTIAL}')",
        id.as_str()
    ))
    .execute(&mut connection)
    .expect("legacy account inserted");
    diesel::sql_query(format!(
        "INSERT INTO provider_repository \
         (id, provider_account_id, remote_repository_id, display_name, full_path) \
         VALUES ('{}', '{}', '99001', 'owner/repo', 'owner/repo')",
        repository_id.as_str(),
        id.as_str()
    ))
    .execute(&mut connection)
    .expect("legacy repository inserted");

    let applied = connection.run_next_migration(MIGRATIONS).expect("origin migration applied");
    assert_eq!(applied.to_string(), ORIGIN_VERSION);
    let stored = store::find_provider_account(&mut connection, &id)
        .expect("account lookup")
        .expect("legacy account retained");
    assert_eq!(stored.origin, DEFAULT_ORIGIN);
    assert_eq!(stored.host.as_str(), ACCOUNT_HOST);
    assert_eq!(stored.remote_account_id, REMOTE_ACCOUNT_ID);
    let repository =
        diesel::sql_query("SELECT provider_account_id FROM provider_repository WHERE id = ?")
            .bind::<diesel::sql_types::Text, _>(repository_id.as_str())
            .get_result::<HistoricalRepositoryOwner>(&mut connection)
            .expect("legacy repository retained");
    assert_eq!(repository.provider_account_id, id.as_str());

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("origin migration reverted");
    assert_eq!(reverted.to_string(), ORIGIN_VERSION);
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("origin migration reapplied");
    assert_eq!(reapplied.to_string(), ORIGIN_VERSION);
    let again = store::find_provider_account(&mut connection, &id)
        .expect("account lookup")
        .expect("legacy account retained after reapply");
    assert_eq!(again.origin, DEFAULT_ORIGIN);
}

#[test]
fn equal_host_and_remote_id_with_different_origins_are_distinct_accounts() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let template = provider_account();
    let accounts: Vec<_> = [DEFAULT_ORIGIN, PORT_ORIGIN, PATH_ORIGIN]
        .into_iter()
        .map(|origin| ProviderAccountRegistration {
            provider_kind: template.provider_kind,
            deployment: template.deployment,
            host: template.host.clone(),
            origin: origin.to_string(),
            remote_account_id: template.remote_account_id.clone(),
            credential_reference: template.credential_reference.clone(),
            login: template.login.clone(),
        })
        .collect();
    let mut registered = Vec::new();
    for account in &accounts {
        registered.push(
            store::register_provider_account(&mut connection, account)
                .expect("distinct account registered"),
        );
    }
    let listed = store::list_provider_accounts(&mut connection).expect("accounts listed");
    assert_eq!(listed.len(), EXPECTED_ACCOUNT_ROWS);
    for account in &accounts {
        let found = store::find_provider_account_by_natural_key(
            &mut connection,
            StoredProviderKind::GitHub,
            &account.host,
            &account.origin,
            &account.remote_account_id,
        )
        .expect("natural key lookup")
        .expect("distinct account found");
        assert_eq!(found.origin, account.origin);
    }
    let ids: std::collections::HashSet<RecordId> = listed.into_iter().map(|row| row.id).collect();
    assert_eq!(ids.len(), EXPECTED_ACCOUNT_ROWS);
    let registered_ids: std::collections::HashSet<RecordId> =
        registered.into_iter().map(|row| row.id).collect();
    assert_eq!(registered_ids.len(), EXPECTED_ACCOUNT_ROWS);
}
