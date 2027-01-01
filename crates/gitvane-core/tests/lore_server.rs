use gitvane_core::lore_server::{confirm_host, host_to_confirm, server_at};
use store::open_app_sql_store;

const ADDRESS: &str = "lore://lore.example.test/team";
const HOST: &str = "lore.example.test";

#[test]
fn a_lore_server_is_usable_only_after_its_host_was_confirmed() {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let unconfirmed = server_at(&store, ADDRESS).expect_err("unconfirmed");
    assert_eq!(host_to_confirm(&unconfirmed), Some(HOST));
    assert_eq!(confirm_host(&store, ADDRESS).expect("confirm"), HOST);
    let server = server_at(&store, ADDRESS).expect("server");
    assert_eq!(server.confirmed, [HOST]);
    assert!(server.token.is_none());
    let other = server_at(&store, "lore://other.example.test/team").expect_err("other");
    assert_eq!(host_to_confirm(&other), Some("other.example.test"));
}
