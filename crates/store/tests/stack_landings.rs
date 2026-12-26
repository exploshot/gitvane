use redb::{Database, TableDefinition};
use store::engine::{RecordKey, STACK_LANDINGS};
use store::{
    durable_engine_path, forget_stack_landing, open_app_sql_store, remember_stack_landing,
    remembered_stack_landings, stack_landing_remembered,
};

const REPOSITORY: &str = "/code/kept/.git";

#[test]
fn a_damaged_landing_record_hides_no_other_and_can_be_forgotten() {
    const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    remember_stack_landing(&store, REPOSITORY, "readable", "{}").expect("remember");
    drop(store);
    let damaged = RecordKey::new().text(REPOSITORY).text("damaged");
    let database = Database::create(durable_engine_path(scratch.path())).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        let key = [STACK_LANDINGS.prefix().bytes, damaged.as_bytes()].concat();
        table
            .insert(key.as_slice(), [0, 0, 0, 0, 0, 0, 0, 1, u8::MAX].as_slice())
            .expect("raw insert");
    }
    transaction.commit().expect("raw commit");
    drop(database);

    let store = open_app_sql_store(scratch.path()).expect("reopen");
    let listed = remembered_stack_landings(&store, REPOSITORY).expect("list");
    let readable: Vec<_> = listed.iter().map(|(id, value)| (id.as_str(), value.is_ok())).collect();
    assert_eq!(readable, [("damaged", false), ("readable", true)]);
    assert!(stack_landing_remembered(&store, REPOSITORY, "damaged").expect("remembered"));

    forget_stack_landing(&store, REPOSITORY, "damaged").expect("forget");
    assert!(!stack_landing_remembered(&store, REPOSITORY, "damaged").expect("forgotten"));
    assert_eq!(remembered_stack_landings(&store, REPOSITORY).expect("list").len(), 1);
}
