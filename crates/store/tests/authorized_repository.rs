use rusqlite::params;
use store::{
    load_authorized_repositories, open_app_sql_store, record_authorized_repository,
    remove_authorized_repository, sql_database_path, DurableGrantee,
    AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES, AUTHORIZED_REPOSITORY_MAX_PATH_BYTES,
};

#[test]
fn grants_survive_reopen_are_upserted_and_are_isolated_by_grantee() {
    let root = tempfile::tempdir().unwrap();
    {
        let store = open_app_sql_store(root.path()).unwrap();
        record_authorized_repository(&store, DurableGrantee::Gui, "directory:1:2", "/repo/one")
            .unwrap();
        record_authorized_repository(&store, DurableGrantee::Gui, "directory:3:4", "/repo/two")
            .unwrap();
        record_authorized_repository(
            &store,
            DurableGrantee::Gui,
            "directory:1:2",
            "/repo/one-updated",
        )
        .unwrap();
        record_authorized_repository(&store, DurableGrantee::Cli, "directory:1:2", "/repo/cli")
            .unwrap();
    }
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

#[test]
fn corrupt_gui_rows_recover_without_authorizing_or_deleting_valid_rows() {
    let root = tempfile::tempdir().unwrap();
    {
        let store = open_app_sql_store(root.path()).unwrap();
        record_authorized_repository(&store, DurableGrantee::Gui, "directory:1:2", "/repo/good")
            .unwrap();
    }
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
