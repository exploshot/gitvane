use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use store::engine::{DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, Engine, MigrationBackup};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 20;
const _: () = assert!(ENGINE_FORMAT > PREVIOUS_ENGINE_FORMAT);
const TEAM_TRUSTED_PREFIX: [u8; 2] = [0x3E, 0x01];
const UNRELATED_PREFIX: [u8; 2] = [0x31, 0x05];
const STORED_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION: u64 = 7;
const LEGACY_KEYS: [[u8; 3]; 2] = [[1, 2, 3], [4, 5, 6]];
const UNRELATED_KEY_SUFFIX: [u8; 3] = [9, 9, 9];
const UNRELATED_PAYLOAD: [u8; 2] = [7, 7];
const REPOSITORY_A: &str = "repository-a";
const REPOSITORY_B: &str = "repository-b";
const DEVICE_ONE: &str = "device-one";
const DEVICE_TWO: &str = "device-two";
const PEER_ADDRESS: &str = "127.0.0.1:4433";

fn record(payload: &[u8]) -> Vec<u8> {
    [RECORD_VERSION.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT], payload].concat()
}

fn prefixed(prefix: &[u8; 2], suffix: &[u8]) -> Vec<u8> {
    [prefix.as_slice(), suffix].concat()
}

fn count_prefix(database: &Database, prefix: &[u8; 2]) -> usize {
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    table
        .iter()
        .expect("iter")
        .filter(|entry| entry.as_ref().expect("entry").0.value().starts_with(prefix))
        .count()
}

#[test]
fn legacy_global_trust_is_dropped_and_other_keyspaces_survive() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    Engine::open_at(
        &path,
        DEFAULT_COMMIT_LIMITS,
        PREVIOUS_ENGINE_FORMAT,
        &[],
        MigrationBackup::Skip,
    )
    .expect("create previous engine")
    .close()
    .expect("close");
    let unrelated_key = prefixed(&UNRELATED_PREFIX, &UNRELATED_KEY_SUFFIX);
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            for suffix in LEGACY_KEYS {
                table
                    .insert(
                        prefixed(&TEAM_TRUSTED_PREFIX, &suffix).as_slice(),
                        record(&[]).as_slice(),
                    )
                    .expect("seed trust");
            }
            table
                .insert(unrelated_key.as_slice(), record(&UNRELATED_PAYLOAD).as_slice())
                .expect("seed unrelated");
        }
        transaction.commit().expect("raw commit");
    }
    let seeded = Database::open(&path).expect("raw reopen seeded");
    let population = count_prefix(&seeded, &TEAM_TRUSTED_PREFIX);
    assert!(population >= 1);
    assert_eq!(population, LEGACY_KEYS.len());
    drop(seeded);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");
    let database = Database::open(&path).expect("raw reopen");
    assert_eq!(count_prefix(&database, &TEAM_TRUSTED_PREFIX), 0);
    assert_eq!(count_prefix(&database, &UNRELATED_PREFIX), 1);
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    let unrelated = table.get(unrelated_key.as_slice()).expect("get").expect("record");
    assert_eq!(unrelated.value(), record(&UNRELATED_PAYLOAD).as_slice());
}

#[test]
fn trust_is_keyed_per_repository() {
    let directory = tempfile::tempdir().expect("tempdir");
    let store = store::open_peer_sql_store(directory.path()).expect("store");
    store::trust_device(&store, REPOSITORY_A, DEVICE_ONE).expect("trust a");
    store::trust_device(&store, REPOSITORY_B, DEVICE_ONE).expect("trust b");
    store::trust_device(&store, REPOSITORY_B, DEVICE_TWO).expect("trust b two");
    let for_a = store::list_trusted_devices(&store, REPOSITORY_A).expect("list a");
    assert_eq!(for_a, vec![DEVICE_ONE.to_owned()]);
    assert_eq!(store::list_trusted_devices(&store, REPOSITORY_B).expect("list b").len(), 2);
    assert_eq!(store::list_all_trusted_devices(&store).expect("all").len(), 2);
    assert!(store::untrust_device(&store, REPOSITORY_A, DEVICE_ONE).expect("untrust"));
    assert!(store::list_trusted_devices(&store, REPOSITORY_A).expect("list a").is_empty());
    assert_eq!(store::list_trusted_devices(&store, REPOSITORY_B).expect("list b").len(), 2);
}

#[test]
fn untrusting_a_device_without_trust_drops_its_stale_addresses() {
    let directory = tempfile::tempdir().expect("tempdir");
    let store = store::open_peer_sql_store(directory.path()).expect("store");
    store::remember_team_peer_address(&store, DEVICE_ONE, PEER_ADDRESS).expect("remember");
    assert_eq!(store::team_peer_addresses(&store).expect("addresses").len(), 1);
    assert!(!store::untrust_device(&store, REPOSITORY_A, DEVICE_ONE).expect("untrust"));
    assert!(store::team_peer_addresses(&store).expect("addresses").is_empty());
}
