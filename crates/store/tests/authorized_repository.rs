use store::engine::{AUTHORIZED_REPOSITORIES, RecordKey};
use store::{
    DurableGrantee, SqlStore, count_raw_durable_blobs_for_test, get_raw_durable_blob_for_test,
    load_authorized_repositories, open_app_sql_store, put_raw_durable_blob_for_test,
    record_authorized_repository, rekey_authorized_repository, remove_authorized_repository,
};

const GUI: &str = "gui";

fn grant_key(identity: &str) -> RecordKey {
    RecordKey::new().text(GUI).text(identity)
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
