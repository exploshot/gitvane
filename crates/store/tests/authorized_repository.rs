use shared_errors::Error;
use store::engine::{AUTHORIZED_REPOSITORIES, RecordKey};
use store::{
    AUTHORIZED_REPOSITORY_ENCODING_VERSION, AUTHORIZED_REPOSITORY_LIST_LIMIT,
    AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES, AUTHORIZED_REPOSITORY_MAX_PATH_BYTES,
    AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES, AuthorizedRepositoryGrant,
    DURABLE_RECORD_BUDGET_BYTES, DurableGrantee, SqlStore, count_raw_durable_blobs_for_test,
    get_raw_durable_blob_for_test, load_authorized_repositories, open_app_sql_store,
    put_raw_durable_blob_for_test, put_raw_durable_blobs_for_test, record_authorized_repository,
    rekey_authorized_repository, remove_authorized_repository,
};

const SUBJECT: &str = "durable.authorized_repositories";
const GUI: &str = "gui";

fn grant_key(identity: &str) -> RecordKey {
    RecordKey::new().text(GUI).text(identity)
}

fn grant_payload(identity: &str) -> Vec<u8> {
    let grant = AuthorizedRepositoryGrant {
        identity: identity.to_owned(),
        canonical_path: "/repo".to_owned(),
        granted_at_unix_seconds: 1,
    };
    let mut payload = vec![AUTHORIZED_REPOSITORY_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&grant).unwrap());
    payload
}

fn insert_grant(store: &SqlStore, identity: &str) {
    put_raw_durable_blob_for_test(
        store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key(identity),
        identity,
        &grant_payload(identity),
    )
    .unwrap();
}

fn fill_to_limit(store: &SqlStore) {
    let entries: Vec<(RecordKey, String, Vec<u8>)> = (0..AUTHORIZED_REPOSITORY_LIST_LIMIT)
        .map(|index| {
            let identity = format!("directory:{index:04}");
            (grant_key(&identity), identity.clone(), grant_payload(&identity))
        })
        .collect();
    put_raw_durable_blobs_for_test(store, &AUTHORIZED_REPOSITORIES, &entries).unwrap();
}

fn stored_count(store: &SqlStore) -> usize {
    count_raw_durable_blobs_for_test(store, &AUTHORIZED_REPOSITORIES).unwrap()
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
    let store = open_app_sql_store(root.path()).unwrap();
    let valid_payload = get_raw_durable_blob_for_test(
        &store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key("directory:1:2"),
    )
    .unwrap()
    .unwrap()
    .payload;
    put_raw_durable_blob_for_test(
        &store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key("directory:3:4"),
        "directory:3:4",
        &[255u8, 1, 2],
    )
    .unwrap();
    put_raw_durable_blob_for_test(
        &store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key("directory:5:6"),
        "directory:5:6",
        &valid_payload,
    )
    .unwrap();
    let gui = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(gui.grants.len(), 1);
    assert_eq!(gui.grants[0].identity, "directory:1:2");
    assert_eq!(gui.recoveries.len(), 2);
    assert_eq!(stored_count(&store), 3);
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
    fill_to_limit(&store);

    let full = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(full.grants.len(), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    assert!(full.recoveries.is_empty());

    let overflow_identity = format!("directory:{AUTHORIZED_REPOSITORY_LIST_LIMIT:04}");
    insert_grant(&store, &overflow_identity);
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(Error::Store { operation: "durable_list", table, .. }) if table == SUBJECT
    ));
    assert!(remove_authorized_repository(&store, DurableGrantee::Gui, &overflow_identity).unwrap());

    let oversized = vec![0_u8; AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES + 1];
    put_raw_durable_blob_for_test(
        &store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key("directory:0000"),
        "directory:0000",
        &oversized,
    )
    .unwrap();
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(Error::Store { operation: "durable_oversized", table, detail })
            if table == SUBJECT
                && detail == format!("durable payload exceeds budget {AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES} bytes")
    ));

    assert!(remove_authorized_repository(&store, DurableGrantee::Gui, "directory:0000").unwrap());
    let oversized_identity = "x".repeat(AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES + 1);
    insert_grant(&store, &oversized_identity);
    assert!(matches!(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        Err(Error::Store { operation: "durable_oversized", table, detail })
            if table == SUBJECT
                && detail == format!("durable record key exceeds budget {AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES} bytes")
    ));
}

#[test]
fn grant_limit_rejects_new_identity_and_allows_update_at_capacity() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    fill_to_limit(&store);
    assert_eq!(stored_count(&store), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);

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
            if table == SUBJECT && detail == "authorized repository grant limit reached"
    ));

    assert_eq!(stored_count(&store), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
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
fn rekey_onto_an_existing_identity_is_refused_and_never_creates_a_duplicate() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let old = "directory:1:2";
    let new = "volume:00000000000000000000000000000001:2";
    record_authorized_repository(&store, DurableGrantee::Gui, old, "/repo").unwrap();
    record_authorized_repository(&store, DurableGrantee::Gui, new, "/other").unwrap();
    assert!(rekey_authorized_repository(&store, DurableGrantee::Gui, old, new, "/repo").is_err());
    let grants = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap().grants;
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().any(|grant| grant.identity == old && grant.canonical_path == "/repo"));
    assert!(grants.iter().any(|grant| grant.identity == new && grant.canonical_path == "/other"));
}

#[test]
fn oversized_existing_grant_can_be_replaced_at_capacity() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    fill_to_limit(&store);
    assert_eq!(stored_count(&store), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    let oversized = vec![0_u8; DURABLE_RECORD_BUDGET_BYTES + 1];
    put_raw_durable_blob_for_test(
        &store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key("directory:0000"),
        "directory:0000",
        &oversized,
    )
    .unwrap();

    record_authorized_repository(&store, DurableGrantee::Gui, "directory:0000", "/repo/replaced")
        .unwrap();

    let load = load_authorized_repositories(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(load.grants.len(), AUTHORIZED_REPOSITORY_LIST_LIMIT as usize);
    let updated = load.grants.iter().find(|grant| grant.identity == "directory:0000").unwrap();
    assert_eq!(updated.canonical_path, "/repo/replaced");
}
