use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use crate::sql_support::scratch;
use store::engine::{
    CONFIRMED_LFS_ADDRESSES, DEFAULT_COMMIT_LIMITS, Engine, RecordKey, TEAM_SPACES,
    stored_engine_format,
};
use store::{
    DURABLE_ENGINE_FILE_NAME, confirm_lfs_address, confirmed_lfs_address, forget_lfs_address,
    open_app_sql_store,
};

const PREVIOUS_ENGINE_FORMAT: u32 = 28;
const STORED_VALUE: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 1, 1, 7];
const WORKSPACE: &str = "remote://build.example.test/work/files";
const OTHER_WORKSPACE: &str = "remote://build.example.test:2222/work/files";
const ADDRESS: &str = "https://forge.example.test/team/files.git/info/lfs";

#[test]
fn a_store_without_confirmed_addresses_opens_and_keeps_its_records() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let key = [TEAM_SPACES.prefix().bytes, RecordKey::new().text("kept").as_bytes()].concat();
    let record: RawRecord = (key.clone(), STORED_VALUE.to_vec());
    legacy_engine(&path, PREVIOUS_ENGINE_FORMAT, std::slice::from_ref(&record));

    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let addresses = engine
        .snapshot()
        .expect("snapshot")
        .scan_prefix(&CONFIRMED_LFS_ADDRESSES, &RecordKey::new())
        .expect("addresses");
    assert!(addresses.is_empty());
    engine.close().expect("close");

    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format > PREVIOUS_ENGINE_FORMAT);
    assert_eq!(records_with_prefix(&path, &key), [record]);
}

#[test]
fn a_confirmed_address_belongs_to_one_workspace_until_it_is_forgotten() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let known = |workspace| {
        let known = confirmed_lfs_address(&store, workspace).expect("read");
        known.map(|known| (known.address, known.is_inside))
    };
    assert_eq!(known(WORKSPACE), None);
    confirm_lfs_address(&store, WORKSPACE, ADDRESS, false).expect("confirm");
    assert_eq!(known(WORKSPACE), Some((ADDRESS.to_owned(), false)));
    assert_eq!(known(OTHER_WORKSPACE), None);
    confirm_lfs_address(&store, WORKSPACE, ADDRESS, true).expect("confirm again");
    assert_eq!(known(WORKSPACE), Some((ADDRESS.to_owned(), true)));

    let other = format!("{ADDRESS}/other");
    assert!(confirm_lfs_address(&store, WORKSPACE, &other, false).is_err());
    assert_eq!(known(WORKSPACE), Some((ADDRESS.to_owned(), true)));

    assert!(forget_lfs_address(&store, WORKSPACE).expect("forget"));
    assert!(!forget_lfs_address(&store, WORKSPACE).expect("forget twice"));
    assert_eq!(known(WORKSPACE), None);
}

#[test]
fn only_a_remote_workspace_and_a_bounded_address_are_accepted() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let long = format!("https://forge.example.test/{}", "a".repeat(8 * 1024));
    let refused = [("/work/files", ADDRESS), (WORKSPACE, ""), (WORKSPACE, long.as_str())];
    for (workspace, address) in refused {
        assert!(confirm_lfs_address(&store, workspace, address, false).is_err(), "{workspace}");
    }
    assert_eq!(confirmed_lfs_address(&store, WORKSPACE).expect("read"), None);
}
