use gitvane_gpui::model::{ConstellationSession, DetailLevel};

use shared_types::{
    DiffSide, ReviewAnalysisPage, ReviewAnchor, ReviewChangeKind, ReviewFile,
    ReviewFileLineCoverage, ReviewNodeId, ReviewNodeRanking, ReviewOrderReason, ReviewPriority,
    ReviewRelation, ReviewRelationEvidence, ReviewRelationKind, ReviewRole, ReviewSection,
    ReviewSectionTree, ReviewStack, ReviewStackCohesion, ReviewStackTree, ReviewTree,
};

const CHAIN: [&str; 4] = ["a.rs", "b.rs", "c.rs", "d.rs"];
const LAYOUT_WIDTH: f32 = 1920.0;

fn ranking(order_rank: u32) -> ReviewNodeRanking {
    ReviewNodeRanking {
        role: ReviewRole::Core,
        order_rank,
        order_reason: ReviewOrderReason::NoRelationEvidence,
        score: 0,
        score_breakdown: Vec::new(),
    }
}

fn anchor(path: &str, side: DiffSide) -> ReviewAnchor {
    ReviewAnchor {
        file_path: path.to_owned(),
        side,
        line_start: 1,
        line_end: 2,
        base_oid: "base".to_owned(),
        head_oid: "head".to_owned(),
        context_hash: "context".to_owned(),
        target_hash: "target".to_owned(),
    }
}

fn chain_file(path: &str, rank: u32) -> ReviewFile {
    let section = ReviewSection {
        id: path.to_owned(),
        content_anchor: path.to_owned(),
        title: path.to_owned(),
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        changed_line_ranges: vec![anchor(path, DiffSide::New), anchor(path, DiffSide::Old)],
        ranking: ranking(rank),
    };
    ReviewFile {
        id: path.to_owned(),
        path: path.to_owned(),
        previous_path: None,
        review_priority: ReviewPriority::Primary,
        change_kind: ReviewChangeKind::Runtime,
        explanation: String::new(),
        line_coverage: ReviewFileLineCoverage::Complete,
        section_tree: Some(ReviewSectionTree { sections: vec![section], branches: Vec::new() }),
        ranking: ranking(rank),
    }
}

fn relation(from: &str, to: &str, kind: ReviewRelationKind) -> ReviewRelation {
    let node = |file: &str| ReviewNodeId::Section {
        file_id: file.to_owned(),
        section_id: file.to_owned(),
    };
    ReviewRelation {
        from_node_id: node(from),
        to_node_id: node(to),
        kind,
        weight: 1,
        evidence: ReviewRelationEvidence::SharedSymbol { symbol: "sum".to_owned() },
    }
}

fn chain_page() -> ReviewAnalysisPage {
    let files: Vec<ReviewFile> =
        CHAIN.iter().zip(0..).map(|(path, rank)| chain_file(path, rank)).collect();
    let mut relations: Vec<ReviewRelation> = CHAIN
        .windows(2)
        .map(|pair| relation(pair[0], pair[1], ReviewRelationKind::SymbolDefUse))
        .collect();
    relations.push(relation(CHAIN[0], CHAIN[2], ReviewRelationKind::SymbolDefUse));
    relations.push(relation(CHAIN[0], CHAIN[3], ReviewRelationKind::ModuleImport));
    ReviewAnalysisPage {
        generation: "g".to_owned(),
        ordinal: 0,
        next_ordinal: None,
        stack: ReviewStack {
            id: "stack".to_owned(),
            title: "stack".to_owned(),
            explanation: String::new(),
            file_ids: CHAIN.iter().map(|path| (*path).to_owned()).collect(),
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

#[test]
fn zoom_over_a_card_focuses_it_at_near_detail() {
    let mut session = ConstellationSession::default();
    session.begin_load();
    session.receive(&[chain_page()]);
    session.set_drawable(CHAIN.iter().map(|path| (*path).to_owned()).collect());
    session.settle((LAYOUT_WIDTH, 1080.0));
    session.zoom_step(-1, (0.0, 0.0));
    let scene = session.scene().expect("scene");
    let population = scene.ids.len();
    assert_eq!(population, CHAIN.len());
    let unit = scene.ids[1];
    let pointer = session.viewport().to_screen(scene.nodes[1].center());
    assert_ne!(session.level(), DetailLevel::Near);
    session.pinch(0.1, pointer, None);
    assert_eq!(session.level(), DetailLevel::Near);
    assert_eq!(session.selected(), Some(unit));
}

#[test]
fn resized_cards_keep_their_own_sizes_after_reordered_streaming_reload() {
    let mut session = ConstellationSession::default();
    let page = chain_page();
    session.begin_load();
    session.receive(std::slice::from_ref(&page));
    session.set_drawable(CHAIN.iter().map(|path| (*path).to_owned()).collect());
    session.settle((LAYOUT_WIDTH, 1080.0));
    session.zoom_step(1, (0.0, 0.0));
    session.zoom_step(1, (0.0, 0.0));
    assert_eq!(session.level(), DetailLevel::Near);
    let scene = session.scene().expect("scene");
    assert_eq!(scene.ids.len(), CHAIN.len());
    let nodes = session.constellation().expect("constellation").nodes();
    let unit = nodes.iter().position(|node| node.path == CHAIN[0]).expect("first file");
    let node = &nodes[unit];
    let id = node.id.clone();
    let file_id = node.file_id.clone();
    let slot = scene.ids.iter().position(|id| *id == unit).expect("first file card");
    let at = scene.nodes[slot].center();
    session.begin_resize(unit, gitvane_gpui::model::CardEdge::Right, at);
    session.drag_to((at.0 + 100.0, at.1));
    session.end_drag();
    let scene = session.scene().expect("resized scene");
    let expected = scene.nodes[scene.ids.iter().position(|id| *id == unit).expect("card")].width;
    let mut reordered = page.clone();
    for file in &mut reordered.files {
        file.ranking.order_rank = u32::MAX - file.ranking.order_rank;
    }
    let later_index =
        reordered.files.iter().position(|file| file.id == file_id).expect("same file");
    let later = reordered.files.remove(later_index);
    session.begin_load();
    session.receive(&[reordered.clone()]);
    session.begin_load();
    session.receive(&[reordered.clone()]);
    reordered.ordinal += 1;
    reordered.files = vec![later];
    session.receive(&[reordered]);
    session.settle((LAYOUT_WIDTH, 1080.0));
    session.zoom_step(1, (0.0, 0.0));
    session.zoom_step(1, (0.0, 0.0));
    let nodes = session.constellation().expect("reloaded").nodes();
    assert_eq!(nodes.len(), CHAIN.len());
    let reloaded =
        nodes.iter().position(|node| node.id == id && node.file_id == file_id).expect("same card");
    assert_ne!(reloaded, unit);
    let scene = session.scene().expect("reloaded scene");
    let slot = scene.ids.iter().position(|id| *id == reloaded).expect("visible card");
    assert_eq!(scene.nodes[slot].width, expected);
}

#[test]
fn constellation_zoom_readout_tracks_zoom_steps_and_fit() {
    let mut session = ConstellationSession::default();
    session.begin_load();
    session.receive(&[chain_page()]);
    session.set_drawable(CHAIN.iter().map(|path| (*path).to_owned()).collect());
    session.settle((LAYOUT_WIDTH, 1080.0));
    session.zoom_step(-1, (0.0, 0.0));
    session.zoom_step(-1, (0.0, 0.0));
    assert_eq!(session.level(), DetailLevel::Far);
    assert_eq!(session.zoom_percent(), 40);
    session.zoom_step(1, (0.0, 0.0));
    assert_eq!(session.zoom_percent(), 100);
    session.zoom_step(1, (0.0, 0.0));
    assert_eq!(session.zoom_percent(), 200);
    session.fit();
    assert_eq!(session.zoom_percent(), (session.level().zoom() * 100.0).round() as u8);
}
