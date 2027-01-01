use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use crate::sql_support::scratch;
use store::engine::{RecordKey, TEAM_SPACES};
use store::{
    DURABLE_ENGINE_FILE_NAME, confirm_lore_host, confirmed_lore_hosts, forget_lore_host,
    open_app_sql_store,
};

const PREVIOUS_ENGINE_FORMAT: u32 = 32;
const STORED_VALUE: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 1, 1, 7];

#[test]
fn a_lore_host_stays_confirmed_until_it_is_forgotten_and_older_records_stay() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let key = [TEAM_SPACES.prefix().bytes, RecordKey::new().text("kept").as_bytes()].concat();
    let record: RawRecord = (key.clone(), STORED_VALUE.to_vec());
    legacy_engine(&path, PREVIOUS_ENGINE_FORMAT, std::slice::from_ref(&record));
    {
        let store = open_app_sql_store(directory.path()).expect("store");
        assert!(confirmed_lore_hosts(&store).expect("hosts").is_empty());
        for host in ["lore.example.test", "sign-in.example.test", "lore.example.test"] {
            confirm_lore_host(&store, host).expect("confirm");
        }
        let known = confirmed_lore_hosts(&store).expect("hosts");
        assert_eq!(known, ["lore.example.test", "sign-in.example.test"]);
        assert!(forget_lore_host(&store, "lore.example.test").expect("forget"));
        assert!(!forget_lore_host(&store, "lore.example.test").expect("forget twice"));
        assert_eq!(confirmed_lore_hosts(&store).expect("hosts"), ["sign-in.example.test"]);
        for host in [String::new(), "a".repeat(256)] {
            assert!(confirm_lore_host(&store, &host).is_err(), "{host}");
        }
    }
    assert_eq!(records_with_prefix(&path, &key), [record]);
}
