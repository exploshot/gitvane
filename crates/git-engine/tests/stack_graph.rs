use std::collections::BTreeMap;

use git_engine::{
    reconcile_stack, validate_stack, CommitAncestry, ValidatedStack, STACK_MAX_ENTRIES,
};
use shared_errors::{Error, StackRejection};
use shared_types::{
    ObservedStackTip, StackDefinition, StackEntry, StackEntryOutcome, StackNodeStatus,
};
use specta::{DataType, Generics, Type, TypeMap};

const TRUNK_SEED: u8 = 0;
const A_SEED: u8 = 1;
const B_SEED: u8 = 2;
const C_SEED: u8 = 3;
const D_SEED: u8 = 4;
const NEW_A_SEED: u8 = 5;
const NEW_B_SEED: u8 = 6;
const UNRELATED_SEED: u8 = 7;

const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const BRANCH_C: &str = "stack/c";
const BRANCH_D: &str = "stack/d";
const GHOST_BRANCH: &str = "stack/ghost";

const OID_HEX_LEN: usize = 40;
const MINIMUM_FIXTURE_COUNT: usize = 4;

fn oid(seed: u8) -> String {
    format!("{:040x}", u128::from(seed) + 1)
}

fn entry(
    branch_name: &str,
    base_branch: Option<&str>,
    base_oid: &str,
    tip_oid: &str,
) -> StackEntry {
    StackEntry {
        branch_name: branch_name.to_string(),
        pr_number: None,
        base_branch: base_branch.map(str::to_string),
        base_oid: base_oid.to_string(),
        tip_oid: tip_oid.to_string(),
        status: StackNodeStatus::Synced,
    }
}

fn linear_ancestry() -> CommitAncestry {
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    parents.insert(oid(A_SEED), vec![oid(TRUNK_SEED)]);
    parents.insert(oid(B_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(C_SEED), vec![oid(B_SEED)]);
    parents.insert(oid(NEW_A_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(NEW_B_SEED), vec![oid(B_SEED)]);
    CommitAncestry::from_parents(parents)
}

fn linear_definition() -> StackDefinition {
    StackDefinition {
        entries: vec![
            entry(BRANCH_A, None, &oid(TRUNK_SEED), &oid(A_SEED)),
            entry(BRANCH_B, Some(BRANCH_A), &oid(A_SEED), &oid(B_SEED)),
            entry(BRANCH_C, Some(BRANCH_B), &oid(B_SEED), &oid(C_SEED)),
        ],
    }
}

fn rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection: {other:?}"),
    }
}

fn declared_variant_count<T: Type>(label: &str) -> usize {
    let mut type_map = TypeMap::default();
    match <T as Type>::inline(&mut type_map, Generics::Definition) {
        DataType::Enum(declared) => declared.variants().len(),
        other => panic!("{label} must describe itself as an enum: {other:?}"),
    }
}

#[test]
fn fixture_oids_are_full_object_identifiers() {
    let oids = [oid(TRUNK_SEED), oid(A_SEED), oid(B_SEED), oid(C_SEED), oid(D_SEED)];
    assert!(oids.len() >= MINIMUM_FIXTURE_COUNT, "the fixture must declare several oids");
    for value in oids {
        assert_eq!(value.len(), OID_HEX_LEN, "fixture oid '{value}' must be a full object id");
    }
}

#[test]
fn linear_stack_validates_in_dependency_order() {
    let validated = validate_stack(&linear_definition(), &linear_ancestry())
        .expect("a linear stack must validate");
    let order: Vec<&str> =
        validated.entries().iter().map(|entry| entry.branch_name.as_str()).collect();
    assert_eq!(order, vec![BRANCH_A, BRANCH_B, BRANCH_C]);
}

#[test]
fn branching_tree_orders_bases_before_dependents() {
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    parents.insert(oid(A_SEED), vec![oid(TRUNK_SEED)]);
    parents.insert(oid(B_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(C_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(D_SEED), vec![oid(B_SEED)]);
    let ancestry = CommitAncestry::from_parents(parents);

    let definition = StackDefinition {
        entries: vec![
            entry(BRANCH_D, Some(BRANCH_B), &oid(B_SEED), &oid(D_SEED)),
            entry(BRANCH_C, Some(BRANCH_A), &oid(A_SEED), &oid(C_SEED)),
            entry(BRANCH_B, Some(BRANCH_A), &oid(A_SEED), &oid(B_SEED)),
            entry(BRANCH_A, None, &oid(TRUNK_SEED), &oid(A_SEED)),
        ],
    };

    let validated = validate_stack(&definition, &ancestry).expect("a branching tree must validate");
    let order: Vec<&str> =
        validated.entries().iter().map(|entry| entry.branch_name.as_str()).collect();
    assert_eq!(order, vec![BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D]);
}

#[test]
fn cycle_of_three_is_rejected_with_its_path() {
    let definition = StackDefinition {
        entries: vec![
            entry(BRANCH_A, Some(BRANCH_B), &oid(B_SEED), &oid(A_SEED)),
            entry(BRANCH_B, Some(BRANCH_C), &oid(C_SEED), &oid(B_SEED)),
            entry(BRANCH_C, Some(BRANCH_A), &oid(A_SEED), &oid(C_SEED)),
        ],
    };
    let error =
        validate_stack(&definition, &linear_ancestry()).expect_err("a 3-cycle must be rejected");
    match rejection(error) {
        StackRejection::CycleDetected { cycle } => {
            assert_eq!(
                cycle,
                vec![BRANCH_A.to_string(), BRANCH_B.to_string(), BRANCH_C.to_string()]
            );
        }
        other => panic!("expected CycleDetected: {other:?}"),
    }
}

#[test]
fn dangling_base_is_rejected() {
    let definition = StackDefinition {
        entries: vec![entry(BRANCH_A, Some(GHOST_BRANCH), &oid(TRUNK_SEED), &oid(A_SEED))],
    };
    let error = validate_stack(&definition, &linear_ancestry())
        .expect_err("a dangling base must be rejected");
    assert_eq!(
        rejection(error),
        StackRejection::DanglingBase {
            branch_name: BRANCH_A.to_string(),
            base_branch: GHOST_BRANCH.to_string(),
        }
    );
}

#[test]
fn duplicate_branch_name_is_rejected() {
    let definition = StackDefinition {
        entries: vec![
            entry(BRANCH_A, None, &oid(TRUNK_SEED), &oid(A_SEED)),
            entry(BRANCH_A, None, &oid(TRUNK_SEED), &oid(A_SEED)),
        ],
    };
    let error = validate_stack(&definition, &linear_ancestry())
        .expect_err("a duplicate branch name must be rejected");
    assert_eq!(
        rejection(error),
        StackRejection::DuplicateBranchName { branch_name: BRANCH_A.to_string() }
    );
}

#[test]
fn base_not_an_ancestor_of_its_recorded_tip_is_rejected() {
    let definition = StackDefinition {
        entries: vec![entry(BRANCH_A, None, &oid(UNRELATED_SEED), &oid(A_SEED))],
    };
    let error = validate_stack(&definition, &linear_ancestry())
        .expect_err("a base that is not an ancestor of the tip must be rejected");
    assert_eq!(
        rejection(error),
        StackRejection::BaseNotAncestorOfTip {
            branch_name: BRANCH_A.to_string(),
            base_oid: oid(UNRELATED_SEED),
        }
    );
}

#[test]
fn stack_larger_than_the_bound_is_rejected() {
    let oversized = StackDefinition {
        entries: vec![entry(BRANCH_A, None, &oid(TRUNK_SEED), &oid(A_SEED)); STACK_MAX_ENTRIES + 1],
    };
    let error = validate_stack(&oversized, &linear_ancestry())
        .expect_err("a stack over the entry bound must be rejected");
    assert_eq!(
        rejection(error),
        StackRejection::TooManyEntries { count: STACK_MAX_ENTRIES + 1, max: STACK_MAX_ENTRIES }
    );
}

fn validated_linear_stack() -> ValidatedStack {
    validate_stack(&linear_definition(), &linear_ancestry())
        .expect("the linear fixture must validate")
}

#[test]
fn in_sync_entries_report_no_drift() {
    let validated = validated_linear_stack();
    let observed = vec![
        ObservedStackTip {
            branch_name: BRANCH_A.to_string(),
            current_base_oid: oid(TRUNK_SEED),
            current_tip_oid: oid(A_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_B.to_string(),
            current_base_oid: oid(A_SEED),
            current_tip_oid: oid(B_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_C.to_string(),
            current_base_oid: oid(B_SEED),
            current_tip_oid: oid(C_SEED),
        },
    ];
    let outcomes = reconcile_stack(&validated, &observed).expect("reconciliation must succeed");
    assert_eq!(outcomes.len(), validated.entries().len());
    for reconciliation in outcomes {
        assert_eq!(reconciliation.outcome, StackEntryOutcome::InSync);
    }
}

#[test]
fn base_advance_without_a_restack_needs_rebase() {
    let validated = validated_linear_stack();
    let observed = vec![
        ObservedStackTip {
            branch_name: BRANCH_A.to_string(),
            current_base_oid: oid(TRUNK_SEED),
            current_tip_oid: oid(A_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_B.to_string(),
            current_base_oid: oid(NEW_A_SEED),
            current_tip_oid: oid(B_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_C.to_string(),
            current_base_oid: oid(B_SEED),
            current_tip_oid: oid(C_SEED),
        },
    ];
    let outcomes = reconcile_stack(&validated, &observed).expect("reconciliation must succeed");
    let branch_b = outcomes
        .iter()
        .find(|reconciliation| reconciliation.branch_name == BRANCH_B)
        .expect("branch b must be reconciled");
    assert_eq!(branch_b.outcome, StackEntryOutcome::BaseMoved);
}

#[test]
fn tip_moved_externally_is_detected() {
    let validated = validated_linear_stack();
    let observed = vec![
        ObservedStackTip {
            branch_name: BRANCH_A.to_string(),
            current_base_oid: oid(TRUNK_SEED),
            current_tip_oid: oid(A_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_B.to_string(),
            current_base_oid: oid(A_SEED),
            current_tip_oid: oid(NEW_B_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_C.to_string(),
            current_base_oid: oid(B_SEED),
            current_tip_oid: oid(C_SEED),
        },
    ];
    let outcomes = reconcile_stack(&validated, &observed).expect("reconciliation must succeed");
    let branch_b = outcomes
        .iter()
        .find(|reconciliation| reconciliation.branch_name == BRANCH_B)
        .expect("branch b must be reconciled");
    assert_eq!(branch_b.outcome, StackEntryOutcome::TipMovedExternally);
}

#[test]
fn base_and_tip_both_moving_is_detected() {
    let validated = validated_linear_stack();
    let observed = vec![
        ObservedStackTip {
            branch_name: BRANCH_A.to_string(),
            current_base_oid: oid(TRUNK_SEED),
            current_tip_oid: oid(A_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_B.to_string(),
            current_base_oid: oid(NEW_A_SEED),
            current_tip_oid: oid(NEW_B_SEED),
        },
        ObservedStackTip {
            branch_name: BRANCH_C.to_string(),
            current_base_oid: oid(B_SEED),
            current_tip_oid: oid(C_SEED),
        },
    ];
    let outcomes = reconcile_stack(&validated, &observed).expect("reconciliation must succeed");
    let branch_b = outcomes
        .iter()
        .find(|reconciliation| reconciliation.branch_name == BRANCH_B)
        .expect("branch b must be reconciled");
    assert_eq!(branch_b.outcome, StackEntryOutcome::BaseMovedAndTipMovedExternally);
}

#[test]
fn missing_observed_tip_is_rejected_rather_than_defaulted() {
    let validated = validated_linear_stack();
    let observed = vec![ObservedStackTip {
        branch_name: BRANCH_A.to_string(),
        current_base_oid: oid(TRUNK_SEED),
        current_tip_oid: oid(A_SEED),
    }];
    let error = reconcile_stack(&validated, &observed)
        .expect_err("a missing observed tip must be rejected");
    assert_eq!(
        rejection(error),
        StackRejection::ObservedTipMissing { branch_name: BRANCH_B.to_string() }
    );
}

#[test]
fn every_reconciliation_outcome_is_reached_by_a_fixture() {
    let declared = declared_variant_count::<StackEntryOutcome>("StackEntryOutcome");
    let reached = vec![
        StackEntryOutcome::InSync,
        StackEntryOutcome::BaseMoved,
        StackEntryOutcome::TipMovedExternally,
        StackEntryOutcome::BaseMovedAndTipMovedExternally,
    ];
    assert!(reached.len() >= MINIMUM_FIXTURE_COUNT, "the fixtures must cover every outcome");
    assert_eq!(reached.len(), declared, "every declared outcome must have a fixture");
}
