use diesel::prelude::*;
use shared_errors::Error;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};

use crate::sql_support::{open_before_durable, open_in, revert_through, scratch, seeded_id};

const HOST_NORMALIZATION_VERSION: &str = "00000000000013";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const ACCOUNT_LOGIN: &str = "octocat";
const UNREPRESENTABLE_ACCOUNT_SEED: &str = "c8";
const UNREPRESENTABLE_STORED_HOST: &str = "git hub.com";
const UNREPRESENTABLE_REMOTE_ID: &str = "4720";
const MIXED_CASE_STORED_HOST: &str = "GitLab.Corp";
const TRAILING_DOT_STORED_HOST: &str = "gitlab.example.";
const DEFAULT_PORT_STORED_HOST: &str = "git.internal:443";
const ADDRESS_LITERAL_STORED_HOST: &str = "[FD00::1]";
const DEFAULT_PORT_SUFFIX: &str = ":443";
const LEGACY_HOST_CASES: [(&str, &str, &str, &str); 4] = [
    ("c3", "4711", MIXED_CASE_STORED_HOST, "gitlab.corp"),
    ("c4", "4712", TRAILING_DOT_STORED_HOST, "gitlab.example"),
    ("c5", "4713", DEFAULT_PORT_STORED_HOST, "git.internal"),
    ("c6", "4714", ADDRESS_LITERAL_STORED_HOST, "[fd00::1]"),
];
const WHOLE_TABLE_HOSTS: [(&str, &str, &str); 3] =
    [("d1", "5001", "github.com"), ("d2", "5002", "gitlab.corp"), ("d3", "5003", "[fd00::1]")];

fn insert_legacy_account(connection: &mut SqliteConnection, seed: &str, host: &str, remote: &str) {
    diesel::sql_query(format!(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
         VALUES ('{}', 'github', 'cloud', '{host}', '{remote}', '{CREDENTIAL}')",
        seeded_id(seed).as_str()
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

fn account_record(seed: &str, remote: &str, host: &str) -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: seeded_id(seed),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::SelfHosted,
        host: ProviderHost::parse(host).expect("fixture provider host"),
        origin: format!("https://{}:443", host),
        remote_account_id: remote.to_string(),
        credential_reference: CredentialReference::parse(CREDENTIAL)
            .expect("fixture credential reference"),
        login: Some(ACCOUNT_LOGIN.to_string()),
    }
}

// see NGG-344: ProviderHost narrows the column on the read path, so every row
// the old String column accepted has to be normalized before it is loaded.
#[test]
fn upgrading_past_the_host_normalization_migration_normalizes_every_stored_host() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, HOST_NORMALIZATION_VERSION);
    for (seed, remote, stored, _) in LEGACY_HOST_CASES {
        insert_legacy_account(&mut connection, seed, stored, remote);
    }

    let before = hosts_in_order(&mut connection);
    assert_eq!(before.len(), LEGACY_HOST_CASES.len(), "the migration must have rows to normalize");
    assert!(before.iter().any(|host| *host != host.to_ascii_lowercase()));
    assert!(before.iter().any(|host| host.ends_with('.')));
    assert!(before.iter().any(|host| host.ends_with(DEFAULT_PORT_SUFFIX)));
    assert!(before.iter().any(|host| host.starts_with('[')));
    assert!(
        before
            .iter()
            .zip(LEGACY_HOST_CASES.iter())
            .all(|(stored, (_, _, _, normalized))| stored != normalized),
        "no seeded row may already be normalized, or the migration proves nothing"
    );

    crate::sql_support::apply_remaining_historical_migrations(&mut connection);

    let after = hosts_in_order(&mut connection);
    let expected: Vec<String> =
        LEGACY_HOST_CASES.iter().map(|(_, _, _, normalized)| (*normalized).to_string()).collect();
    assert_eq!(after, expected, "normalized hosts: {after:?}");

    let mut resolved = 0usize;
    for (seed, _, _, normalized) in LEGACY_HOST_CASES {
        let host = ProviderHost::parse(normalized).expect("normalized host");
        use store::sql_schema::provider_account::dsl;

        let accounts: Vec<(RecordId, String)> = dsl::provider_account
            .filter(dsl::host.eq(host.as_str()))
            .select((dsl::id, dsl::host))
            .load(&mut connection)
            .expect("provider account lookup by host");
        assert_eq!(accounts.len(), 1, "host {normalized} resolved {} accounts", accounts.len());
        assert_eq!(accounts[0].0, seeded_id(seed));
        assert_eq!(accounts[0].1, host.as_str());
        resolved += 1;
    }
    assert_eq!(resolved, LEGACY_HOST_CASES.len());
}

// see NGG-344: a row the normalization cannot represent is named, never
// dropped and never rewritten to a guess.
#[test]
fn a_stored_host_the_normalization_cannot_represent_refuses_the_open_and_names_the_row() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, HOST_NORMALIZATION_VERSION);
    insert_legacy_account(
        &mut connection,
        UNREPRESENTABLE_ACCOUNT_SEED,
        UNREPRESENTABLE_STORED_HOST,
        UNREPRESENTABLE_REMOTE_ID,
    );
    let before = hosts_in_order(&mut connection);
    assert_eq!(before, vec![UNREPRESENTABLE_STORED_HOST.to_string()]);
    assert!(
        ProviderHost::parse(UNREPRESENTABLE_STORED_HOST).is_err(),
        "the seeded host must be one the type cannot hold"
    );

    match store::open_migrated(&store::sql_database_path(directory.path())) {
        Ok(_) => panic!("a non-conforming stored host must refuse the open"),
        Err(Error::Validation { reason }) => {
            assert!(reason.contains(seeded_id(UNREPRESENTABLE_ACCOUNT_SEED).as_str()), "{reason}");
            assert!(reason.contains(UNREPRESENTABLE_STORED_HOST), "{reason}");
        }
        Err(other) => panic!("the refusal produced the wrong variant: {other:?}"),
    }

    assert_eq!(
        hosts_in_order(&mut connection),
        vec![UNREPRESENTABLE_STORED_HOST.to_string()],
        "the refused open must leave the row untouched"
    );
}

#[test]
fn reverting_the_host_normalization_migration_keeps_every_row() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, HOST_NORMALIZATION_VERSION);
    for (seed, remote, stored, _) in LEGACY_HOST_CASES {
        insert_legacy_account(&mut connection, seed, stored, remote);
    }
    crate::sql_support::apply_remaining_historical_migrations(&mut connection);
    let normalized = hosts_in_order(&mut connection);
    assert_eq!(normalized.len(), LEGACY_HOST_CASES.len());

    revert_through(&mut connection, HOST_NORMALIZATION_VERSION);

    assert_eq!(
        hosts_in_order(&mut connection),
        normalized,
        "the lossy down must keep every row it normalized"
    );
}

// see NGG-344: one row the type cannot hold used to kill the whole listing, so
// the list-all path is pinned against the widest host the column may carry.
#[test]
fn listing_every_provider_account_survives_an_address_literal_host() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let mut written = 0usize;
    for (seed, remote, host) in WHOLE_TABLE_HOSTS {
        store::upsert_provider_account(&mut connection, &account_record(seed, remote, host))
            .expect("provider account written");
        written += 1;
    }
    assert_eq!(written, WHOLE_TABLE_HOSTS.len());
    assert!(WHOLE_TABLE_HOSTS.iter().any(|(_, _, host)| host.starts_with('[')));

    let mut reopened = open_in(directory.path());
    let listed = store::list_provider_accounts(&mut reopened).expect("provider account listing");
    assert_eq!(listed.len(), WHOLE_TABLE_HOSTS.len(), "listed accounts: {listed:?}");
    for (seed, _, host) in WHOLE_TABLE_HOSTS {
        let expected = ProviderHost::parse(host).expect("fixture provider host");
        let found = listed
            .iter()
            .find(|account| account.id == seeded_id(seed))
            .expect("every written account must be listed");
        assert_eq!(found.host, expected);
    }
}
