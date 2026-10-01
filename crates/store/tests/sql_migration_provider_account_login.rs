use diesel::prelude::*;
use store::{CredentialReference, PullRequestCacheRegistration};

use crate::sql_support::{
    insert_provider_account_before_origin, open_before_durable, open_in, provider_account,
    revert_through, scratch, seeded_id,
};

const LOGIN_VERSION: &str = "00000000000015";
const FIRST_ACCOUNT_SEED: &str = "c3";
const SECOND_ACCOUNT_SEED: &str = "c4";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const GIT_HOST: &str = "github.com";
const FIRST_REMOTE_ID: &str = "4711";
const SECOND_REMOTE_ID: &str = "4712";
const RECONNECTED_LOGIN: &str = "octocat";
const REMOTE_REPOSITORY_ID: &str = "99001";
const REPOSITORY_FULL_PATH: &str = "exploshot/gitvane";
const LEGACY_ROWS: usize = 2;
const SEEDED_AT: i64 = 1_700_000_000;

fn insert_legacy_account(connection: &mut SqliteConnection, seed: &str, remote: &str) {
    diesel::sql_query(format!(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
         VALUES ('{}', 'github', 'cloud', '{GIT_HOST}', '{remote}', '{CREDENTIAL}')",
        seeded_id(seed).as_str()
    ))
    .execute(connection)
    .expect("legacy provider account inserted");
}

fn remote_ids_in_order(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::provider_account::dsl;

    dsl::provider_account
        .order(dsl::remote_account_id.asc())
        .select(dsl::remote_account_id)
        .load::<String>(connection)
        .expect("stored remote account ids")
}

fn logins_in_order(connection: &mut SqliteConnection) -> Vec<Option<String>> {
    use store::sql_schema::provider_account::dsl;

    dsl::provider_account
        .order(dsl::remote_account_id.asc())
        .select(dsl::login)
        .load::<Option<String>>(connection)
        .expect("stored logins")
}

fn login_column_present(connection: &mut SqliteConnection) -> bool {
    use store::sql_schema::provider_account::dsl;

    dsl::provider_account.select(dsl::login).load::<Option<String>>(connection).is_ok()
}

fn registration_with_login(login: Option<String>) -> PullRequestCacheRegistration {
    let account = provider_account();
    PullRequestCacheRegistration {
        provider_kind: account.provider_kind,
        deployment: account.deployment,
        host: account.host,
        origin: account.origin,
        remote_account_id: account.remote_account_id,
        credential_reference: CredentialReference::parse(CREDENTIAL)
            .expect("fixture credential reference"),
        login,
        remote_repository_id: REMOTE_REPOSITORY_ID.to_string(),
        display_name: REPOSITORY_FULL_PATH.to_string(),
        full_path: REPOSITORY_FULL_PATH.to_string(),
    }
}

// see NGG-339: a row written before the migration has no login, and inventing
// one would seed a filter that silently matches somebody else's reviews.
#[test]
fn upgrading_past_the_login_migration_leaves_every_legacy_login_absent() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, LOGIN_VERSION);
    assert!(
        !login_column_present(&mut connection),
        "the reverted schema must not already carry login"
    );

    insert_legacy_account(&mut connection, FIRST_ACCOUNT_SEED, FIRST_REMOTE_ID);
    insert_legacy_account(&mut connection, SECOND_ACCOUNT_SEED, SECOND_REMOTE_ID);
    let before = remote_ids_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_ROWS, "the migration must have legacy rows to carry forward");

    crate::sql_support::apply_remaining_historical_migrations(&mut connection);

    assert!(login_column_present(&mut connection), "the migration must add the column");
    let after = logins_in_order(&mut connection);
    assert_eq!(after.len(), LEGACY_ROWS);
    assert!(after.iter().all(Option::is_none), "no legacy login may be invented: {after:?}");
    assert_eq!(remote_ids_in_order(&mut connection), before);
}

// see NGG-339: seeding stays unrecorded while the login is absent, so the next
// sync that stores one gets the presets it could not build before.
#[test]
fn a_login_less_account_defers_preset_seeding_until_a_registration_stores_the_login() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let mut account = provider_account();
    account.login = None;
    store::upsert_provider_account(&mut connection, &account).expect("login-less account written");

    let first = store::seed_default_presets_once(&mut connection, &account, SEEDED_AT)
        .expect("first seed attempt");
    assert!(
        matches!(first, store::PresetSeedOutcome::Deferred),
        "a login-less account cannot seed an identity preset"
    );
    let owned = store::load_saved_pr_views_owned_by_account(&mut connection, &account.id)
        .expect("owned views after deferral");
    assert!(owned.views.is_empty() && owned.rejected.is_empty());

    let second = store::seed_default_presets_once(&mut connection, &account, SEEDED_AT + 1)
        .expect("second seed attempt");
    assert!(
        matches!(second, store::PresetSeedOutcome::Deferred),
        "a deferred seed must not be recorded as done"
    );

    let registered = store::register_pull_request_cache(
        &mut connection,
        &registration_with_login(Some(RECONNECTED_LOGIN.to_string())),
    )
    .expect("registration with a login");
    assert_eq!(registered.account.id, account.id);
    assert_eq!(registered.account.login.as_deref(), Some(RECONNECTED_LOGIN));

    let reloaded = store::find_provider_account(&mut connection, &account.id)
        .expect("account reloaded")
        .expect("account still stored");
    assert_eq!(reloaded.login.as_deref(), Some(RECONNECTED_LOGIN));

    let retry = store::seed_default_presets_once(&mut connection, &reloaded, SEEDED_AT + 2)
        .expect("seed after the login arrived");
    match retry {
        store::PresetSeedOutcome::Performed(seed) => {
            assert_eq!(seed.seeded.len(), store::DEFAULT_PRESET_COUNT);
        }
        other => panic!("a stored login must seed the presets, got {other:?}"),
    }
}

#[test]
fn reverting_the_login_migration_drops_the_column_and_keeps_every_row() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    let account = provider_account();
    insert_provider_account_before_origin(&mut connection, &account).expect("account written");
    assert_eq!(logins_in_order(&mut connection), vec![account.login.clone()]);

    revert_through(&mut connection, LOGIN_VERSION);

    assert!(!login_column_present(&mut connection), "the down must drop the column");
    assert_eq!(
        remote_ids_in_order(&mut connection),
        vec![account.remote_account_id.clone()],
        "reverting must not drop the account row"
    );
}
