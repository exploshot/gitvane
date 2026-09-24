use std::collections::{BTreeMap, BTreeSet, HashMap};

fn count() -> usize {
    BTreeMap::<u8, u8>::new().len()
}
