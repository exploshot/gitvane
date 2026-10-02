use std::collections::{BTreeMap, BTreeSet};

fn count() -> usize {
    BTreeMap::<u8, u8>::new().len()
}
