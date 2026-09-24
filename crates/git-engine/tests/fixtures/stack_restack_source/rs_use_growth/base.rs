use std::collections::BTreeMap;

fn count() -> usize {
    BTreeMap::<u8, u8>::new().len()
}
