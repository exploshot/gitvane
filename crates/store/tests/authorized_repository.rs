use rusqlite::params;
use shared_errors::Error;
use store::{
    AUTHORIZED_REPOSITORY_ENCODING_VERSION, AUTHORIZED_REPOSITORY_LIST_LIMIT,
    AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES, AUTHORIZED_REPOSITORY_MAX_PATH_BYTES,
    AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES, AuthorizedRepositoryGrant,
    DURABLE_RECORD_BUDGET_BYTES, DurableGrantee, initialize_fresh_durable_state,
    load_authorized_repositories, open_app_sql_store, open_peer_sql_store,
    record_authorized_repository, rekey_authorized_repository, remove_authorized_repository,
    sql_database_path,
};

fn insert_grant(connection: &rusqlite::Connection, identity: &str) {
    let grant = AuthorizedRepositoryGrant {
        identity: identity.to_owned(),
        canonical_path: "/repo".to_owned(),
        granted_at_unix_seconds: 1,
    };
    let mut payload = vec![AUTHORIZED_REPOSITORY_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&grant).unwrap());
    connection
        .execute(
            "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES (?1, ?2, ?3)",
            params!["gui", identity, payload],
        )
        .unwrap();
}

#[test]
fn peers_refuse_partial_legacy_grants_until_completion() {
    let root = tempfile::tempdir().unwrap();
    let gui = open_app_sql_store(root.path()).unwrap();
    let peer = open_peer_sql_store(root.path()).unwrap();
    let source = root.path().join("state.redb");
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    insert_grant(&connection, "directory:1:2");
    std::fs::write(&source, []).unwrap();

    assert!(matches!(open_peer_sql_store(root.path()), Err(Error::StoreBusy { .. })));
    assert!(matches!(
        load_authorized_repositories(&peer, DurableGrantee::Gui),
        Err(Error::StoreBusy { .. })
    ));

    initialize_fresh_durable_state(&gui, &source).unwrap();
    let grants = load_authorized_repositories(&peer, DurableGrantee::Gui).unwrap().grants;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].identity, "directory:1:2");
    let reopened = open_peer_sql_store(root.path()).unwrap();
    assert_eq!(
        load_authorized_repositories(&reopened, DurableGrantee::Gui).unwrap().grants.len(),
        1
    );
}

#[tokio::test]
async fn grants_survive_reopen_are_upserted_and_are_isolated_by_grantee() {
    let root = tempfile::tempdir().unwrap();
    let first = open_app_sql_store(root.path()).unwrap();
    record_authorized_repository(&first, DurableGrantee::Gui, "directory:1:2", "/repo/one")
        .unwrap();
    record_authorized_repository(&first, DurableGrantee::Gui, "directory:3:4", "/repo/two")
        .unwrap();
    record_authorized_repository(&first, DurableGrantee::Gui, "directory:1:2", "/repo/one-updated")
        .unwrap();
    record_authorized_repository(&first, DurableGrantee::Cli, "directory:1:2", "/repo/cli")
        .unwrap();
    first.close().await.expect("close first owner");
    let store = open_app_sql_store(root.path()).unwrap();
    let gui = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(gui.grants.len(), 2);
    assert_eq!(gui.grants[0].identity, "directory:1:2");
    assert_eq!(gui.grants[0].canonical_path, "/repo/one-updated");
    assert!(gui.recoveries.is_empty());
    let cli = load_authorized_repositories(&store, DurableGrantee::Cli).unwrap();
    assert_eq!(cli.grants.len(), 1);
    assert_eq!(cli.grants[0].identity, "directory:1:2");
    assert_eq!(cli.grants[0].canonical_path, "/repo/cli");
    assert!(remove_authorized_repository(&store, DurableGrantee::Gui, "directory:1:2").unwrap());
    assert!(!remove_authorized_repository(&store, DurableGrantee::Gui, "directory:1:2").unwrap());
    let remaining_gui = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(remaining_gui.grants.len(), 1);
    assert_eq!(remaining_gui.grants[0].identity, "directory:3:4");
    assert_eq!(remaining_gui.grants[0].canonical_path, "/repo/two");
    assert_eq!(
        load_authorized_repositories(&store, DurableGrantee::Cli).unwrap().grants[0].canonical_path,
        "/repo/cli"
    );
}

#[tokio::test]
async fn corrupt_gui_rows_recover_without_authorizing_or_deleting_valid_rows() {
    let root = tempfile::tempdir().unwrap();
    let first = open_app_sql_store(root.path()).unwrap();
    record_authorized_repository(&first, DurableGrantee::Gui, "directory:1:2", "/repo/good")
        .unwrap();
    first.close().await.expect("close first owner");
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    connection.execute(
        "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES (?1, ?2, ?3)",
        params!["gui", "directory:3:4", [255u8, 1, 2]],
    ).unwrap();
    let valid_payload: Vec<u8> = connection.query_row(
        "SELECT payload FROM durable_authorized_repositories WHERE grantee = 'gui' AND record_key = 'directory:1:2'",
        [],
        |row| row.get(0),
    ).unwrap();
    connection.execute(
        "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) VALUES (?1, ?2, ?3)",
        params!["gui", "directory:5:6", valid_payload],
    ).unwrap();
    drop(connection);
    let store = open_app_sql_store(root.path()).unwrap();
    let gui = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(gui.grants.len(), 1);
    assert_eq!(gui.grants[0].identity, "directory:1:2");
    assert_eq!(gui.recoveries.len(), 2);
    drop(store);
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM durable_authorized_repositories WHERE grantee = 'gui'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn invalid_input_cannot_overwrite_a_prior_authorization() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    record_authorized_repository(&store, DurableGrantee::Gui, "directory:1:2", "/repo/prior")
        .unwrap();
    let rejected = vec![
        (String::new(), "/repo/other".to_owned()),
        ("directory:\u{0001}".to_owned(), "/repo/other".to_owned()),
        ("i".repeat(AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES + 1), "/repo/other".to_owned()),
        ("directory:1:2".to_owned(), String::new()),
        ("directory:1:2".to_owned(), "/repo/\u{0001}".to_owned()),
        ("directory:1:2".to_owned(), "p".repeat(AUTHORIZED_REPOSITORY_MAX_PATH_BYTES + 1)),
    ];
    for (identity, path) in rejected {
        assert!(
            record_authorized_repository(&store, DurableGrantee::Gui, &identity, &path).is_err()
        );
    }
    let load = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(load.grants.len(), 1);
    assert_eq!(load.grants[0].identity, "directory:1:2");
    assert_eq!(load.grants[0].canonical_path, "/repo/prior");
}

#[test]
fn security_listing_bounds_rows_and_payloads_before_decoding() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let mut connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let transaction = connection.transaction().unwrap();
    for index in 0..AUTHORIZED_REPOSITORY_LIST_LIMIT {
        insert_grant(&transaction, &format!("directory:{index:04}"));
    }
    transaction.commit().unwrap();

    let full = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(full.grants.len(), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    assert!(full.recoveries.is_empty());

    let overflow_identity = format!("directory:{AUTHORIZED_REPOSITORY_LIST_LIMIT:04}");
    insert_grant(&connection, &overflow_identity);
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(Error::Store { operation: "durable_security_list", table, detail })
            if table == "durable_authorized_repositories"
                && detail == format!("list exceeds {AUTHORIZED_REPOSITORY_LIST_LIMIT} records")
    ));

    assert_eq!(
        connection
            .execute(
                "DELETE FROM durable_authorized_repositories WHERE grantee = 'gui' AND record_key = ?1",
                params![overflow_identity],
            )
            .unwrap(),
        1
    );
    let oversized = vec![0_u8; AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES + 1];
    assert_eq!(
        connection
            .execute(
                "UPDATE durable_authorized_repositories SET payload = ?1 WHERE grantee = 'gui' AND record_key = ?2",
                params![oversized, "directory:0000"],
            )
            .unwrap(),
        1
    );
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(Error::Store { operation: "durable_oversized", table, detail })
            if table == "durable_authorized_repositories"
                && detail == format!("durable payload exceeds budget {AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES} bytes")
    ));

    assert_eq!(
        connection
            .execute(
                "DELETE FROM durable_authorized_repositories WHERE grantee = 'gui' AND record_key = ?1",
                params!["directory:0000"],
            )
            .unwrap(),
        1
    );
    let oversized_identity = "x".repeat(AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES + 1);
    insert_grant(&connection, &oversized_identity);
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(Error::Store { operation: "durable_security_list", table, detail })
            if table == "durable_authorized_repositories"
                && detail == format!("security key exceeds budget {AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES} bytes")
    ));
}

#[test]
fn grant_limit_rejects_new_identity_and_allows_update_at_capacity() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let mut connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let transaction = connection.transaction().unwrap();
    for index in 0..AUTHORIZED_REPOSITORY_LIST_LIMIT {
        insert_grant(&transaction, &format!("directory:{index:04}"));
    }
    transaction.commit().unwrap();

    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM durable_authorized_repositories WHERE grantee = 'gui'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, AUTHORIZED_REPOSITORY_LIST_LIMIT);

    record_authorized_repository(&store, DurableGrantee::Gui, "directory:0000", "/repo/updated")
        .unwrap();
    assert!(matches!(
        record_authorized_repository(
            &store,
            DurableGrantee::Gui,
            "directory:new",
            "/repo/new",
        ),
        Err(Error::Store { operation: "authorized_repository_validation", table, detail })
            if table == "durable_authorized_repositories"
                && detail == "authorized repository grant limit reached"
    ));

    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM durable_authorized_repositories WHERE grantee = 'gui'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, AUTHORIZED_REPOSITORY_LIST_LIMIT);
    let load = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(load.grants.len(), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    let updated = load.grants.iter().find(|grant| grant.identity == "directory:0000").unwrap();
    assert_eq!(updated.canonical_path, "/repo/updated");
    rekey_authorized_repository(
        &store,
        DurableGrantee::Gui,
        "directory:0000",
        "volume:00000000000000000000000000000001:0",
        "/repo/updated",
    )
    .unwrap();
    let migrated = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(migrated.grants.len(), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    assert!(
        migrated
            .grants
            .iter()
            .any(|grant| grant.identity == "volume:00000000000000000000000000000001:0")
    );
    assert!(!migrated.grants.iter().any(|grant| grant.identity == "directory:0000"));
}

#[test]
fn rekey_failure_rolls_back_the_removed_row_and_never_creates_a_duplicate() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let old = "directory:1:2";
    let new = "volume:00000000000000000000000000000001:2";
    record_authorized_repository(&store, DurableGrantee::Gui, old, "/repo").unwrap();
    let connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_repository_rekey BEFORE INSERT ON durable_authorized_repositories
         WHEN NEW.record_key = 'volume:00000000000000000000000000000001:2'
         BEGIN SELECT RAISE(ABORT, 'injected rekey failure'); END;",
        )
        .unwrap();
    assert!(rekey_authorized_repository(&store, DurableGrantee::Gui, old, new, "/repo").is_err());
    let grants = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap().grants;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].identity, old);
    assert_eq!(grants[0].canonical_path, "/repo");
    connection.execute_batch("DROP TRIGGER fail_repository_rekey;").unwrap();
    record_authorized_repository(&store, DurableGrantee::Gui, new, "/other").unwrap();
    assert!(rekey_authorized_repository(&store, DurableGrantee::Gui, old, new, "/repo").is_err());
    let grants = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap().grants;
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().any(|grant| grant.identity == old && grant.canonical_path == "/repo"));
    assert!(grants.iter().any(|grant| grant.identity == new && grant.canonical_path == "/other"));
}

const PAYLOAD_LIMIT_UPDATE_TRIGGER: &str = "durable_authorized_repositories_payload_limit_update";

#[test]
fn oversized_existing_grant_can_be_replaced_at_capacity() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let mut connection = rusqlite::Connection::open(sql_database_path(root.path())).unwrap();
    let transaction = connection.transaction().unwrap();
    for index in 0..AUTHORIZED_REPOSITORY_LIST_LIMIT {
        insert_grant(&transaction, &format!("directory:{index:04}"));
    }
    transaction.commit().unwrap();
    let existing_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM durable_authorized_repositories WHERE grantee = 'gui'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(existing_count >= 1);
    assert_eq!(existing_count, AUTHORIZED_REPOSITORY_LIST_LIMIT);
    let oversized = vec![0_u8; DURABLE_RECORD_BUDGET_BYTES + 1];
    let trigger: String = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
            params![PAYLOAD_LIMIT_UPDATE_TRIGGER],
            |row| row.get(0),
        )
        .unwrap();
    connection.execute_batch(&format!("DROP TRIGGER {PAYLOAD_LIMIT_UPDATE_TRIGGER}")).unwrap();
    assert_eq!(
        connection
            .execute(
                "UPDATE durable_authorized_repositories SET payload = ?1 WHERE grantee = 'gui' AND record_key = ?2",
                params![oversized, "directory:0000"],
            )
            .unwrap(),
        1
    );
    connection.execute_batch(&trigger).unwrap();
    drop(connection);

    record_authorized_repository(&store, DurableGrantee::Gui, "directory:0000", "/repo/replaced")
        .unwrap();

    let load = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(load.grants.len(), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    let updated = load.grants.iter().find(|grant| grant.identity == "directory:0000").unwrap();
    assert_eq!(updated.canonical_path, "/repo/replaced");
}
