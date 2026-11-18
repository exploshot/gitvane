use std::collections::{HashMap, HashSet};

use shared_types::{
    ReviewAnalysisPage, ReviewFile, ReviewNodeId, ReviewPriority, ReviewRelation,
    ReviewRelationKind,
};

use crate::copy;
use crate::model::node_canvas::{
    Anchor, CanvasInteraction, Dash, Point2, Rect, Scene, SceneEdge, SceneFrame, Viewport,
    hit_test, step_target,
};

pub const ZOOM_MIN: f32 = 0.2;
pub const ZOOM_MAX: f32 = 2.4;
pub const ZOOM_FAR: f32 = 0.4;
pub const ZOOM_MID: f32 = 1.0;
pub const ZOOM_NEAR: f32 = 2.0;
pub const MID_THRESHOLD: f32 = 0.7;
pub const NEAR_THRESHOLD: f32 = 1.5;
pub const COLUMN_GAP_PX: f32 = 28.0;
pub const ROW_GAP_PX: f32 = 20.0;
pub const PADDING_PX: f32 = 32.0;
pub const FRAME_HEADER_PX: f32 = 28.0;
pub const RELATION_EDGE_CAP: usize = 400;
pub const CARD_FAR: (f32, f32) = (168.0, 40.0);
pub const CARD_MID: (f32, f32) = (280.0, 132.0);
pub const CARD_NEAR: (f32, f32) = (400.0, 220.0);

const DASH_IMPORT: Dash = (8.0, 4.0);
const DASH_TEST: Dash = (3.0, 3.0);
const DASH_GENERATED: Dash = (12.0, 4.0);
const DASH_CONFIG: Dash = (2.0, 4.0);
const DASH_SIBLING: Dash = (2.0, 2.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DetailLevel {
    Far,
    Mid,
    Near,
}

impl DetailLevel {
    pub fn from_zoom(zoom: f32) -> Self {
        if zoom >= NEAR_THRESHOLD {
            Self::Near
        } else if zoom >= MID_THRESHOLD {
            Self::Mid
        } else {
            Self::Far
        }
    }

    pub fn zoom(self) -> f32 {
        match self {
            Self::Far => ZOOM_FAR,
            Self::Mid => ZOOM_MID,
            Self::Near => ZOOM_NEAR,
        }
    }

    pub fn card_size(self) -> (f32, f32) {
        match self {
            Self::Far => CARD_FAR,
            Self::Mid => CARD_MID,
            Self::Near => CARD_NEAR,
        }
    }

    pub fn step(self, direction: isize) -> Self {
        match (self, direction.signum()) {
            (Self::Far, 1) => Self::Mid,
            (Self::Mid, 1) => Self::Near,
            (Self::Mid, -1) => Self::Far,
            (Self::Near, -1) => Self::Mid,
            (level, _) => level,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewMode {
    Files,
    Constellation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstellationNode {
    pub id: String,
    pub path: String,
    pub previous_path: Option<String>,
    pub stack: usize,
    pub priority: ReviewPriority,
    pub sections: usize,
    pub hunks: usize,
}

impl ConstellationNode {
    pub fn name(&self) -> &str {
        match self.path.rsplit_once('/') {
            Some((_, name)) => name,
            None => &self.path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstellationStack {
    pub id: String,
    pub title: String,
    pub nodes: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstellationRelation {
    pub from: usize,
    pub to: usize,
    pub kind: ReviewRelationKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeProgress {
    pub reviewed: usize,
    pub total: usize,
}

impl NodeProgress {
    pub fn complete(&self) -> bool {
        self.total > 0 && self.reviewed >= self.total
    }

    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { self.reviewed.min(self.total) as f32 / self.total as f32 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constellation {
    nodes: Vec<ConstellationNode>,
    stacks: Vec<ConstellationStack>,
    relations: Vec<ConstellationRelation>,
    order: Vec<usize>,
    progress: Vec<NodeProgress>,
}

fn relation_file(node: &ReviewNodeId) -> &str {
    match node {
        ReviewNodeId::File { file_id } | ReviewNodeId::Section { file_id, .. } => file_id,
    }
}

fn walk_order(page: &ReviewAnalysisPage) -> Vec<&ReviewFile> {
    let mut files: Vec<&ReviewFile> = page.files.iter().collect();
    files.sort_by(|a, b| a.ranking.order_rank.cmp(&b.ranking.order_rank).then(a.id.cmp(&b.id)));
    let by_id: HashMap<&str, &ReviewFile> =
        page.files.iter().map(|file| (file.id.as_str(), file)).collect();
    let mut children: HashMap<&str, Vec<(u32, &str)>> = HashMap::new();
    for branch in &page.file_tree.tree.branches {
        children
            .entry(branch.parent_id.as_str())
            .or_default()
            .push((branch.order, branch.child_id.as_str()));
    }
    for siblings in children.values_mut() {
        siblings.sort();
    }
    let child_ids: HashSet<&str> =
        page.file_tree.tree.branches.iter().map(|branch| branch.child_id.as_str()).collect();
    let roots =
        files.iter().filter(|file| !child_ids.contains(file.id.as_str())).chain(files.iter());
    let mut visited: HashSet<&str> = HashSet::new();
    let mut walked = Vec::with_capacity(files.len());
    for root in roots {
        let mut pending = vec![root.id.as_str()];
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            if let Some(file) = by_id.get(id) {
                walked.push(*file);
            }
            if let Some(siblings) = children.get(id) {
                pending.extend(siblings.iter().rev().map(|(_, child)| *child));
            }
        }
    }
    walked
}

fn dash_for(kind: ReviewRelationKind) -> Option<Dash> {
    match kind {
        ReviewRelationKind::SymbolDefUse => None,
        ReviewRelationKind::ModuleImport => Some(DASH_IMPORT),
        ReviewRelationKind::TestSubject => Some(DASH_TEST),
        ReviewRelationKind::GeneratedFrom => Some(DASH_GENERATED),
        ReviewRelationKind::ConfigConsumer => Some(DASH_CONFIG),
        ReviewRelationKind::SiblingPath => Some(DASH_SIBLING),
    }
}

impl Constellation {
    pub fn build(pages: &[ReviewAnalysisPage]) -> Option<Self> {
        let mut ordered: Vec<&ReviewAnalysisPage> = pages.iter().collect();
        ordered.sort_by_key(|page| page.ordinal);
        let mut nodes: Vec<ConstellationNode> = Vec::new();
        let mut stacks: Vec<ConstellationStack> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for page in ordered.iter() {
            let stack = stacks.len();
            let mut members = Vec::new();
            for file in walk_order(page) {
                if index.contains_key(&file.id) {
                    continue;
                }
                let sections = match &file.section_tree {
                    Some(tree) => tree.sections.as_slice(),
                    None => &[],
                };
                index.insert(file.id.clone(), nodes.len());
                members.push(nodes.len());
                nodes.push(ConstellationNode {
                    id: file.id.clone(),
                    path: file.path.clone(),
                    previous_path: file.previous_path.clone(),
                    stack,
                    priority: file.review_priority,
                    sections: sections.len(),
                    hunks: sections.iter().map(|section| section.changed_line_ranges.len()).sum(),
                });
            }
            stacks.push(ConstellationStack {
                id: page.stack.id.clone(),
                title: page.stack.title.clone(),
                nodes: members,
            });
        }
        if nodes.is_empty() {
            return None;
        }
        let order = stacks.iter().flat_map(|stack| stack.nodes.iter().copied()).collect();
        let progress =
            nodes.iter().map(|node| NodeProgress { reviewed: 0, total: node.hunks }).collect();
        let mut related: Vec<&ReviewRelation> =
            ordered.iter().flat_map(|page| page.relations.iter()).collect();
        related.sort_by_key(|relation| std::cmp::Reverse(relation.weight));
        let mut seen = HashSet::new();
        let relations = related
            .into_iter()
            .filter_map(|relation| {
                let from = *index.get(relation_file(&relation.from_node_id))?;
                let to = *index.get(relation_file(&relation.to_node_id))?;
                (from != to && seen.insert((from, to, relation.kind)))
                    .then_some(ConstellationRelation { from, to, kind: relation.kind })
            })
            .take(RELATION_EDGE_CAP)
            .collect();
        Some(Self { nodes, stacks, relations, order, progress })
    }

    pub fn nodes(&self) -> &[ConstellationNode] {
        &self.nodes
    }

    pub fn stacks(&self) -> &[ConstellationStack] {
        &self.stacks
    }

    pub fn relations(&self) -> &[ConstellationRelation] {
        &self.relations
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn progress(&self, node: usize) -> Option<NodeProgress> {
        self.progress.get(node).copied()
    }

    pub fn reviewed_nodes(&self) -> usize {
        self.progress.iter().filter(|progress| progress.complete()).count()
    }

    pub fn record_progress(&mut self, node: usize, reviewed: usize) {
        if let Some(progress) = self.progress.get_mut(node) {
            progress.reviewed = reviewed.min(progress.total);
        }
    }

    pub fn scene(&self, level: DetailLevel) -> Scene {
        let (width, height) = level.card_size();
        let mut rects = vec![Rect::default(); self.nodes.len()];
        let mut frames = Vec::with_capacity(self.stacks.len());
        for (column, stack) in self.stacks.iter().enumerate() {
            let x = PADDING_PX + column as f32 * (width + COLUMN_GAP_PX);
            let top = PADDING_PX + FRAME_HEADER_PX;
            for (row, node) in stack.nodes.iter().enumerate() {
                if let Some(rect) = rects.get_mut(*node) {
                    *rect = Rect::new(x, top + row as f32 * (height + ROW_GAP_PX), width, height);
                }
            }
            let rows = stack.nodes.len() as f32;
            frames.push(SceneFrame {
                rect: Rect::new(
                    x,
                    PADDING_PX,
                    width,
                    FRAME_HEADER_PX + rows * height + (rows - 1.0).max(0.0) * ROW_GAP_PX,
                ),
                title: stack.title.clone(),
            });
        }
        let edges = self
            .relations
            .iter()
            .map(|relation| SceneEdge {
                from: relation.from,
                to: relation.to,
                dash: dash_for(relation.kind),
                label: Some(copy::relation_label(relation.kind)),
            })
            .collect();
        Scene::new(rects, edges, frames)
    }

    pub fn fit_level(&self, viewport: Point2) -> DetailLevel {
        let fits = |level: DetailLevel| {
            self.scene(level).bounds.is_some_and(|bounds| {
                bounds.width + PADDING_PX * 2.0 <= viewport.0
                    && bounds.height + PADDING_PX * 2.0 <= viewport.1
            })
        };
        if fits(DetailLevel::Near) {
            DetailLevel::Near
        } else if fits(DetailLevel::Mid) {
            DetailLevel::Mid
        } else {
            DetailLevel::Far
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalysisState {
    Idle,
    Loading,
    Absent,
    Failed,
    Ready(Box<Constellation>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstellationSession {
    state: AnalysisState,
    zoom: f32,
    viewport: Viewport,
    interaction: CanvasInteraction,
    selected: Option<usize>,
    fit_pending: bool,
}

impl Default for ConstellationSession {
    fn default() -> Self {
        Self {
            state: AnalysisState::Idle,
            zoom: ZOOM_FAR,
            viewport: Viewport::new((0.0, 0.0)),
            interaction: CanvasInteraction::default(),
            selected: None,
            fit_pending: false,
        }
    }
}

impl ConstellationSession {
    pub fn state(&self) -> &AnalysisState {
        &self.state
    }

    pub fn requested(&self) -> bool {
        self.state != AnalysisState::Idle
    }

    pub fn loading(&self) -> bool {
        self.state == AnalysisState::Loading
    }

    pub fn begin_load(&mut self) {
        self.state = AnalysisState::Loading;
    }

    pub fn settle_load(&mut self, pages: Option<Vec<ReviewAnalysisPage>>) {
        self.selected = None;
        self.fit_pending = true;
        self.state = match pages.as_deref().and_then(Constellation::build) {
            Some(constellation) => AnalysisState::Ready(Box::new(constellation)),
            None => AnalysisState::Absent,
        };
    }

    pub fn fail_load(&mut self) {
        self.state = AnalysisState::Failed;
    }

    pub fn constellation(&self) -> Option<&Constellation> {
        match &self.state {
            AnalysisState::Ready(constellation) => Some(constellation),
            _ => None,
        }
    }

    pub fn level(&self) -> DetailLevel {
        DetailLevel::from_zoom(self.zoom)
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn scene(&self) -> Option<Scene> {
        self.constellation().map(|constellation| constellation.scene(self.level()))
    }

    pub fn settle(&mut self, size: Point2) {
        self.viewport.size = size;
        if self.fit_pending && size.0 > 0.0 && size.1 > 0.0 && self.constellation().is_some() {
            self.fit();
        }
    }

    pub fn fit(&mut self) {
        let Some(constellation) = self.constellation() else {
            return;
        };
        let level = constellation.fit_level(self.viewport.size);
        let bounds = constellation.scene(level).bounds;
        self.zoom = level.zoom();
        self.fit_pending = false;
        if let Some(bounds) = bounds {
            self.viewport.fit(bounds);
        }
    }

    pub fn pan(&mut self, (dx, dy): Point2) {
        self.viewport.pan_by(dx, dy);
        self.clamp();
    }

    fn clamp(&mut self) {
        if let Some(bounds) = self.scene().and_then(|scene| scene.bounds) {
            self.viewport.clamp(bounds);
        }
    }

    fn zoom_to(&mut self, zoom: f32, pointer: Point2) {
        let Some(before) = self.scene() else {
            return;
        };
        let anchor = Anchor::at(&before.nodes, self.viewport.to_world(pointer));
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        if let (Some(anchor), Some(after)) = (anchor, self.scene())
            && let Some(world) = anchor.world_point(&after.nodes)
        {
            self.viewport.keep_under(pointer, world);
        }
        self.clamp();
    }

    pub fn zoom_step(&mut self, direction: isize, pointer: Point2) {
        self.zoom_to(self.level().step(direction).zoom(), pointer);
    }

    pub fn pinch(&mut self, delta: f32, pointer: Point2) {
        self.zoom_to(self.zoom * (1.0 + delta), pointer);
    }

    pub fn wheel(&mut self, delta_y: f32, pointer: Point2) {
        if let Some(direction) = self.interaction.wheel_zoom(delta_y) {
            self.zoom_step(direction, pointer);
        }
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
    }

    pub fn drag_to(&mut self, point: Point2) {
        if let Some(delta) = self.interaction.drag_to(point) {
            self.pan(delta);
        }
    }

    pub fn end_drag(&mut self) {
        let Some(click) = self.interaction.end() else {
            return;
        };
        if let Some(scene) = self.scene() {
            self.selected = hit_test(&scene.nodes, self.viewport.to_world(click)).or(self.selected);
        }
    }

    pub fn jump_to(&mut self, world: Point2) {
        let half = (self.viewport.size.0 * 0.5, self.viewport.size.1 * 0.5);
        self.viewport.keep_under(half, world);
        self.clamp();
    }

    pub fn step(&mut self, delta: isize) {
        let Some(constellation) = self.constellation() else {
            return;
        };
        let Some(target) = step_target(constellation.order(), self.selected, delta) else {
            return;
        };
        self.selected = Some(target);
        if let Some(rect) = self.scene().and_then(|scene| scene.nodes.get(target).copied()) {
            self.viewport.center_on(rect);
            self.clamp();
        }
    }

    pub fn step_position(&self) -> (Option<usize>, usize) {
        let Some(constellation) = self.constellation() else {
            return (None, 0);
        };
        let order = constellation.order();
        let position =
            self.selected.and_then(|node| order.iter().position(|candidate| *candidate == node));
        (position, order.len())
    }
}
