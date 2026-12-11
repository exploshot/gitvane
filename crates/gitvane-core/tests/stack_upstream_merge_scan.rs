use std::collections::BTreeMap;

use gitvane_core::stack_commands::scan_stack_upstream_merges;
use shared_types::{STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance};

fn node(name: &str, tip: &str) -> StackNode {
    StackNode { branch_name: name.to_owned(), tip_oid: tip.to_owned(), provider_binding: None }
}

fn edge(child: &str, parent: &str, fork: &str) -> StackEdge {
    StackEdge {
        child_branch: child.to_owned(),
        parent_branch: parent.to_owned(),
        fork_oid: fork.to_owned(),
        primary: true,
    }
}

fn chain(nodes: Vec<StackNode>, edges: Vec<StackEdge>) -> Stack {
    Stack {
        id: StackId::new("stack-1".to_owned()),
        repository_identity: "repo".to_owned(),
        trunk_branch: "main".to_owned(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes,
        edges,
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

#[test]
fn a_probe_pairs_each_child_edge_with_its_parent_edge() {
    let stack = chain(
        vec![node("a", "t1"), node("b", "t2"), node("c", "t3")],
        vec![edge("a", "main", "f0"), edge("b", "a", "f1"), edge("c", "b", "f2")],
    );
    let tips = BTreeMap::from([("main".to_owned(), "live-main".to_owned())]);
    let scan = scan_stack_upstream_merges(&stack, &tips);
    assert_eq!(scan.unresolved_edges, 0);
    assert_eq!(scan.probes.len(), 2);
    assert_eq!(scan.probes[0].upstream_branch, "main");
    assert_eq!(scan.probes[0].upstream_tip_oid, "live-main");
    assert_eq!(scan.probes[0].parent_tip_oid, "t1");
    assert_eq!(scan.probes[0].fork_oid, "f0");
    assert_eq!(scan.probes[1].upstream_branch, "a");
    assert_eq!(scan.probes[1].parent_tip_oid, "t2");
}

#[test]
fn an_unresolvable_upstream_tip_is_counted_not_dropped() {
    let stack = chain(
        vec![node("a", "t1"), node("b", "t2")],
        vec![edge("a", "main", "f0"), edge("b", "a", "f1")],
    );
    let scan = scan_stack_upstream_merges(&stack, &BTreeMap::new());
    assert_eq!(scan.probes.len(), 0);
    assert_eq!(scan.unresolved_edges, 1);
}
