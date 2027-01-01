use std::collections::HashSet;

use gitvane_gpui::model::GraphModel;
use shared_types::{BranchRef, GraphSeedFilter, RefKind};

const REFS: [&str; 4] =
    ["refs/heads/main", "refs/heads/feature", "refs/heads/docs", "refs/remotes/origin/main"];
const HIDDEN_POPULATION: usize = 3;
const TARGET_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const GONE_REF: &str = "refs/heads/gone";

fn branch(full_name: &str) -> BranchRef {
    BranchRef {
        name: full_name.to_owned(),
        full_name: full_name.to_owned(),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: TARGET_SHA.to_owned(),
        is_head: false,
        upstream: None,
        upstream_gone: None,
        ahead: 0,
        behind: 0,
        conflicted: false,
    }
}

fn branches() -> Vec<BranchRef> {
    REFS.iter().map(|name| branch(name)).collect()
}

fn filter(hidden: &[&str], solo: Option<&str>) -> Option<GraphSeedFilter> {
    let mut hidden_refs: Vec<String> = hidden.iter().map(|name| (*name).to_owned()).collect();
    hidden_refs.sort();
    hidden_refs.dedup();
    Some(GraphSeedFilter { hidden_refs, solo_ref: solo.map(str::to_owned) })
}

#[test]
fn toggling_hides_and_solos_refs_and_reconciling_drops_vanished_ones() {
    let existing = branches();
    let mut model = GraphModel::default();
    model.set_refs(&existing, &HashSet::new(), None);
    assert_eq!(model.seed_filter(), None);

    model.toggle_hidden(REFS[2]);
    model.toggle_hidden(REFS[1]);
    assert_eq!(model.seed_filter(), filter(&[REFS[1], REFS[2]], None));
    assert!(model.ref_view(REFS[1]).hidden);
    assert!(!model.ref_view(REFS[0]).hidden);

    model.toggle_solo(REFS[0]);
    assert_eq!(model.seed_filter(), filter(&[REFS[1], REFS[2]], Some(REFS[0])));
    assert!(model.ref_view(REFS[0]).solo);

    model.toggle_hidden(REFS[3]);
    assert_eq!(model.seed_filter(), filter(&[REFS[1], REFS[2], REFS[3]], None));
    let population = model.seed_filter().map(|seed| seed.hidden_refs.len());
    assert!(population.is_some_and(|hidden| hidden >= HIDDEN_POPULATION));

    model.toggle_solo(REFS[0]);
    model.toggle_solo(REFS[0]);
    assert!(!model.ref_view(REFS[0]).solo);

    assert!(!model.set_seed_filter(filter(&[REFS[3], REFS[1], REFS[1], REFS[2]], None)));
    assert!(model.set_seed_filter(filter(&[GONE_REF, REFS[2]], Some(GONE_REF))));
    assert!(model.set_refs(&existing, &HashSet::new(), None).filter_dropped);
    assert_eq!(model.seed_filter(), filter(&[REFS[2]], None));
    assert!(!model.set_refs(&existing, &HashSet::new(), None).filter_dropped);

    model.toggle_hidden(REFS[2]);
    assert_eq!(model.seed_filter(), None);
    assert!(!model.set_seed_filter(None));
}
