use gitvane_core::stack_plan::{PlanSeed, seeded_draft};
use shared_errors::Error;

const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER_TIP: &str = "cccccccccccccccccccccccccccccccccccccccc";

#[test]
fn a_fork_or_an_unnamed_branch_seeds_no_stack() {
    for (branch, from_fork) in [(Some("patch-1"), true), (None, false)] {
        let seed = PlanSeed::of_pull_request(branch, from_fork, "title", HEAD);
        assert!(matches!(seed, Err(Error::Validation { .. })), "{seed:?}");
    }
}

#[test]
fn only_the_branch_at_the_pull_request_head_seeds_a_draft() {
    let seed = PlanSeed::of_pull_request(Some("patch-1"), false, "title", HEAD).unwrap();
    for tip in [Some(OTHER_TIP), None] {
        assert!(seeded_draft(None, &seed, tip).is_err());
    }
    assert_eq!(seeded_draft(None, &seed, Some(HEAD)).unwrap().layers.len(), 1);
}
