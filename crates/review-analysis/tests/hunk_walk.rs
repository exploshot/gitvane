use review_analysis::{HunkWalk, derive_hunk_walk};
use shared_types::{
    DiffSide, ReviewAnalysisPage, ReviewAnchor, ReviewChangeKind, ReviewFile,
    ReviewFileLineCoverage, ReviewNodeId, ReviewNodeRanking, ReviewOrderReason, ReviewPriority,
    ReviewRelation, ReviewRelationEvidence, ReviewRelationKind, ReviewRole, ReviewSection,
    ReviewSectionTree, ReviewStack, ReviewStackCohesion, ReviewStackTree, ReviewTree,
};

fn ranking(order_rank: u32) -> ReviewNodeRanking {
    ReviewNodeRanking {
        role: ReviewRole::Core,
        order_rank,
        order_reason: ReviewOrderReason::NoRelationEvidence,
        score: 0,
        score_breakdown: Vec::new(),
    }
}

fn anchor(path: &str, side: DiffSide, start: u32, end: u32) -> ReviewAnchor {
    ReviewAnchor {
        file_path: path.to_owned(),
        side,
        line_start: start,
        line_end: end,
        base_oid: "base".to_owned(),
        head_oid: "head".to_owned(),
        context_hash: "context".to_owned(),
        target_hash: "target".to_owned(),
    }
}

fn section(path: &str, id: &str, rank: u32, start: u32, end: u32) -> ReviewSection {
    ReviewSection {
        id: id.to_owned(),
        content_anchor: id.to_owned(),
        title: id.to_owned(),
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        changed_line_ranges: vec![
            anchor(path, DiffSide::New, start, end),
            anchor(path, DiffSide::Old, start, start),
        ],
        ranking: ranking(rank),
    }
}

fn file(path: &str, rank: u32, sections: Vec<ReviewSection>) -> ReviewFile {
    ReviewFile {
        id: path.to_owned(),
        path: path.to_owned(),
        previous_path: None,
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        line_coverage: ReviewFileLineCoverage::Complete,
        section_tree: Some(ReviewSectionTree { sections, branches: Vec::new() }),
        ranking: ranking(rank),
    }
}

fn node(file_id: &str, section_id: &str) -> ReviewNodeId {
    ReviewNodeId::Section { file_id: file_id.to_owned(), section_id: section_id.to_owned() }
}

fn defuse(from: ReviewNodeId, to: ReviewNodeId) -> ReviewRelation {
    ReviewRelation {
        from_node_id: from,
        to_node_id: to,
        kind: ReviewRelationKind::SymbolDefUse,
        weight: 1,
        evidence: ReviewRelationEvidence::SharedSymbol { symbol: "sum".to_owned() },
    }
}

fn page(files: Vec<ReviewFile>, relations: Vec<ReviewRelation>) -> ReviewAnalysisPage {
    ReviewAnalysisPage {
        generation: "g".to_owned(),
        ordinal: 0,
        next_ordinal: None,
        stack: ReviewStack {
            id: "stack".to_owned(),
            title: "stack".to_owned(),
            explanation: String::new(),
            file_ids: files.iter().map(|file| file.id.clone()).collect(),
            cohesion: ReviewStackCohesion::Unrelated,
        },
        files,
        file_tree: ReviewStackTree {
            stack_id: "stack".to_owned(),
            tree: ReviewTree { branches: Vec::new() },
        },
        relations,
    }
}

fn unit_of(walk: &HunkWalk, title: &str) -> usize {
    let found: Vec<usize> = walk
        .units
        .iter()
        .enumerate()
        .filter(|(_, unit)| unit.title == title)
        .map(|(index, _)| index)
        .collect();
    assert_eq!(found.len(), 1, "title {title}");
    found[0]
}

#[test]
fn every_hunk_is_its_own_card() {
    let walk = derive_hunk_walk(&[page(
        vec![
            file("a.rs", 0, vec![section("a.rs", "a1", 0, 1, 3), section("a.rs", "a2", 1, 10, 12)]),
            file("b.rs", 1, vec![section("b.rs", "b1", 0, 5, 5)]),
        ],
        Vec::new(),
    )]);
    assert_eq!(walk.units.len(), 3);
    assert!(walk.units.iter().all(|unit| unit.nodes.len() == 1));
    assert_eq!(walk.order.len(), 3);
    assert_eq!(walk.trees, 3);
}

#[test]
fn definition_precedes_its_use_across_files() {
    let walk = derive_hunk_walk(&[page(
        vec![
            file("sum.rs", 0, vec![section("sum.rs", "use_sum", 0, 1, 1)]),
            file("main.rs", 1, vec![section("main.rs", "def_sum", 0, 1, 3)]),
        ],
        vec![defuse(node("main.rs", "def_sum"), node("sum.rs", "use_sum"))],
    )]);
    let definition = unit_of(&walk, "def_sum");
    let usage = unit_of(&walk, "use_sum");
    assert_eq!(walk.units[definition].step, 1);
    assert_eq!(walk.units[usage].step, 2);
    assert_eq!(walk.units[usage].parent, Some(definition));
    assert_eq!(walk.units[usage].depth, 1);
    assert_eq!(walk.units[definition].tree, walk.units[usage].tree);
    assert_eq!(walk.trees, 1);
    assert_eq!(walk.order, vec![definition, usage]);
}

#[test]
fn mutually_dependent_hunks_merge_into_one_card() {
    let walk = derive_hunk_walk(&[page(
        vec![
            file("a.rs", 0, vec![section("a.rs", "a1", 0, 1, 2)]),
            file("b.rs", 1, vec![section("b.rs", "b1", 0, 4, 6)]),
            file("c.rs", 2, vec![section("c.rs", "c1", 0, 8, 8)]),
        ],
        vec![
            defuse(node("a.rs", "a1"), node("b.rs", "b1")),
            defuse(node("b.rs", "b1"), node("a.rs", "a1")),
            defuse(node("b.rs", "b1"), node("c.rs", "c1")),
        ],
    )]);
    assert_eq!(walk.units.len(), 2);
    let merged = &walk.units[unit_of(&walk, "a1")];
    assert_eq!(merged.nodes.len(), 2);
    assert_eq!(walk.units[unit_of(&walk, "c1")].parent, Some(unit_of(&walk, "a1")));
}

#[test]
fn unrelated_hunks_form_separate_trees_after_connected_ones() {
    let walk = derive_hunk_walk(&[page(
        vec![
            file("lone.rs", 0, vec![section("lone.rs", "lone", 0, 1, 1)]),
            file("d.rs", 1, vec![section("d.rs", "def", 0, 1, 1)]),
            file("u.rs", 2, vec![section("u.rs", "use", 0, 1, 1)]),
        ],
        vec![defuse(node("d.rs", "def"), node("u.rs", "use"))],
    )]);
    assert_eq!(walk.units.len(), 3);
    assert_eq!(walk.trees, 2);
    let connected = unit_of(&walk, "def");
    let lone = unit_of(&walk, "lone");
    assert_ne!(walk.units[connected].tree, walk.units[lone].tree);
    assert!(walk.units[connected].step < walk.units[lone].step);
    assert_eq!(walk.units[lone].parent, None);
}

#[test]
fn card_carries_range_and_change_counts() {
    let walk = derive_hunk_walk(&[page(
        vec![file("a.rs", 0, vec![section("a.rs", "a1", 0, 10, 14)])],
        Vec::new(),
    )]);
    assert_eq!(walk.units.len(), 1);
    let unit = &walk.units[0];
    assert_eq!(unit.lines, Some((10, 14)));
    assert_eq!(unit.additions, 5);
    assert_eq!(unit.deletions, 1);
    assert_eq!(unit.path, "a.rs");
}
