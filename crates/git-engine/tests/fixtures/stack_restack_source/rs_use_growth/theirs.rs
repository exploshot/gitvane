use std::collections::{BTreeMap, HashMap};

fn count() -> usize {
    BTreeMap::<u8, u8>::new().len()
}
