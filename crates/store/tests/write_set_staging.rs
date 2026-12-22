use store::engine::{RecordKey, STACK_PLAN_TITLES, WriteSet};

const STAGED_VALUE: &str = "staged";
const SIBLING_KEY: &str = "sibling";
const PREFIX_KEY: &str = "prefix";
const NESTED_KEY: &str = "nested";

fn key(name: &str) -> RecordKey {
    RecordKey::new().text(name)
}

fn value() -> String {
    STAGED_VALUE.to_owned()
}

#[test]
fn a_delete_after_a_put_wins() {
    let mut writes = WriteSet::new();
    writes.put(&STACK_PLAN_TITLES, &key(PREFIX_KEY), &value()).expect("stage put");
    writes.delete(&STACK_PLAN_TITLES, &key(PREFIX_KEY)).expect("stage delete");
    assert!(!writes.stages_put(&STACK_PLAN_TITLES, &key(PREFIX_KEY)));
    assert!(writes.stages_delete(&STACK_PLAN_TITLES, &key(PREFIX_KEY)));
}

#[test]
fn a_prefix_delete_after_a_put_removes_the_staged_put() {
    let nested = RecordKey::new().text(PREFIX_KEY).text(NESTED_KEY);
    let mut writes = WriteSet::new();
    writes.put(&STACK_PLAN_TITLES, &nested, &value()).expect("stage put");
    writes.delete_prefix(&STACK_PLAN_TITLES, &key(PREFIX_KEY)).expect("stage prefix delete");
    assert!(!writes.stages_put(&STACK_PLAN_TITLES, &nested));
    assert!(writes.stages_delete(&STACK_PLAN_TITLES, &nested));
    assert!(!writes.stages_delete(&STACK_PLAN_TITLES, &key(SIBLING_KEY)));
}

#[test]
fn a_put_after_a_prefix_delete_is_staged() {
    let nested = RecordKey::new().text(PREFIX_KEY).text(NESTED_KEY);
    let mut writes = WriteSet::new();
    writes.delete_prefix(&STACK_PLAN_TITLES, &key(PREFIX_KEY)).expect("stage prefix delete");
    writes.put(&STACK_PLAN_TITLES, &nested, &value()).expect("stage put");
    assert!(writes.stages_put(&STACK_PLAN_TITLES, &nested));
    assert!(!writes.stages_delete(&STACK_PLAN_TITLES, &nested));
}
