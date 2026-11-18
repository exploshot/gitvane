use std::collections::HashSet;

use review_analysis::{HunkWalk, WalkEdge, WalkStack, WalkUnit, derive_hunk_walk};
use shared_types::{ReviewAnalysisPage, ReviewRelationKind};

use crate::copy;
use crate::model::node_canvas::{
    Anchor, CanvasInteraction, Dash, Point2, Rect, Scene, SceneEdge, SceneFrame, Viewport,
    hit_test, step_target,
};
use crate::theme;

pub const ZOOM_MIN: f32 = 0.2;
pub const ZOOM_MAX: f32 = 2.4;
pub const ZOOM_FAR: f32 = 0.4;
pub const ZOOM_MID: f32 = 1.0;
pub const ZOOM_NEAR: f32 = 2.0;
pub const MID_THRESHOLD: f32 = 0.7;
pub const NEAR_THRESHOLD: f32 = 1.5;
pub const STACK_GAP_PX: f32 = 28.0;
pub const ROW_GAP_PX: f32 = 16.0;
pub const INDENT_PX: f32 = 56.0;
pub const PADDING_PX: f32 = 32.0;
pub const FRAME_HEADER_PX: f32 = 28.0;
pub const FRAME_PAD_PX: f32 = 10.0;
pub const SHELF_WIDTH_PX: f32 = 1280.0;
pub const OPEN_UNFOLDED_MAX_UNITS: usize = 40;
pub const NEAR_DIFF_LINES: usize = 8;
pub const CARD_FAR: (f32, f32) = (240.0, 72.0);
pub const CARD_MID: (f32, f32) = (300.0, 128.0);
pub const CARD_NEAR_WIDTH_PX: f32 = 560.0;
pub const NEAR_HEADER_PX: f32 = 112.0;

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

    pub fn card_width(self) -> f32 {
        match self {
            Self::Far => CARD_FAR.0,
            Self::Mid => CARD_MID.0,
            Self::Near => CARD_NEAR_WIDTH_PX,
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
    walk: HunkWalk,
    progress: Vec<NodeProgress>,
    expanded: Vec<bool>,
    open_hunks: HashSet<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldView {
    pub expanded: bool,
    pub hunks: usize,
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

struct StackLayout {
    shown: Vec<(usize, Point2, f32)>,
    size: Point2,
}

impl Constellation {
    pub fn build(pages: &[ReviewAnalysisPage]) -> Option<Self> {
        let walk = derive_hunk_walk(pages);
        if walk.units.is_empty() {
            return None;
        }
        let progress = walk
            .units
            .iter()
            .map(|unit| NodeProgress { reviewed: 0, total: unit.sections.max(1) })
            .collect();
        let expanded = vec![walk.units.len() <= OPEN_UNFOLDED_MAX_UNITS; walk.stacks.len()];
        Some(Self { walk, progress, expanded, open_hunks: HashSet::new() })
    }

    pub fn nodes(&self) -> &[WalkUnit] {
        &self.walk.units
    }

    pub fn stacks(&self) -> &[WalkStack] {
        &self.walk.stacks
    }

    pub fn edges(&self) -> &[WalkEdge] {
        &self.walk.edges
    }

    pub fn order(&self) -> &[usize] {
        &self.walk.order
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

    fn stack_of(&self, unit: usize) -> Option<usize> {
        self.walk.units.get(unit).map(|node| node.stack)
    }

    pub fn fold_of(&self, unit: usize) -> Option<FoldView> {
        let index = self.stack_of(unit)?;
        let stack = self.walk.stacks.get(index)?;
        let expanded = *self.expanded.get(index)?;
        let hunks = stack.units.len();
        (stack.units.first() == Some(&unit) && hunks > 1).then_some(FoldView { expanded, hunks })
    }

    pub fn toggle_fold(&mut self, unit: usize) {
        if let Some(open) = self.stack_of(unit).and_then(|stack| self.expanded.get_mut(stack)) {
            *open = !*open;
        }
    }

    pub fn hunk_open(&self, unit: usize) -> bool {
        self.open_hunks.contains(&unit)
    }

    pub fn toggle_hunk(&mut self, unit: usize) {
        if !self.open_hunks.remove(&unit) {
            self.open_hunks.insert(unit);
        }
    }

    fn hunk_rows(node: &WalkUnit) -> usize {
        let changed = match node.lines {
            Some((start, end)) => end.saturating_sub(start) + 1 + node.deletions,
            None => node.additions + node.deletions,
        };
        (changed as usize).max(1)
    }

    fn card_height(&self, unit: usize, level: DetailLevel) -> f32 {
        match level {
            DetailLevel::Far => CARD_FAR.1,
            DetailLevel::Mid => CARD_MID.1,
            DetailLevel::Near => {
                let total = self.walk.units.get(unit).map_or(1, Self::hunk_rows);
                let shown = if self.hunk_open(unit) { total } else { total.min(NEAR_DIFF_LINES) };
                let control = usize::from(total > NEAR_DIFF_LINES);
                NEAR_HEADER_PX + (shown + control) as f32 * theme::DIFF_ROW_HEIGHT_PX
            }
        }
    }

    pub fn reveal(&mut self, unit: usize) {
        if let Some(open) = self.stack_of(unit).and_then(|stack| self.expanded.get_mut(stack)) {
            *open = true;
        }
    }

    fn stack_layout(&self, index: usize, level: DetailLevel) -> StackLayout {
        let width = level.card_width();
        let Some(stack) = self.walk.stacks.get(index) else {
            return StackLayout { shown: Vec::new(), size: (0.0, 0.0) };
        };
        let open = self.expanded.get(index).is_some_and(|open| *open);
        let count = if open { stack.units.len() } else { stack.units.len().min(1) };
        let mut shown = Vec::with_capacity(count);
        let (mut deepest, mut top) = (0, 0.0f32);
        for unit in stack.units.iter().take(count) {
            let Some(node) = self.walk.units.get(*unit) else {
                continue;
            };
            let height = self.card_height(*unit, level);
            deepest = deepest.max(node.depth);
            shown.push((*unit, (node.depth as f32 * INDENT_PX, top), height));
            top += height + ROW_GAP_PX;
        }
        StackLayout {
            size: (deepest as f32 * INDENT_PX + width, (top - ROW_GAP_PX).max(0.0)),
            shown,
        }
    }

    fn is_tree_edge(&self, edge: &WalkEdge) -> bool {
        edge.kind == ReviewRelationKind::SymbolDefUse
            && self.walk.units.get(edge.to).is_some_and(|node| node.parent == Some(edge.from))
    }

    pub fn scene(&self, level: DetailLevel, selected: Option<usize>) -> Scene {
        let width = level.card_width();
        let mut ids = Vec::new();
        let mut nodes = Vec::new();
        let mut frames = Vec::with_capacity(self.walk.stacks.len());
        let (mut x, mut y, mut shelf_height) = (PADDING_PX, PADDING_PX, 0.0f32);
        for (index, stack) in self.walk.stacks.iter().enumerate() {
            let layout = self.stack_layout(index, level);
            if layout.shown.is_empty() {
                continue;
            }
            let frame_width = layout.size.0 + FRAME_PAD_PX * 2.0;
            let frame_height = FRAME_HEADER_PX + layout.size.1 + FRAME_PAD_PX;
            if x > PADDING_PX && x + frame_width > PADDING_PX + SHELF_WIDTH_PX {
                x = PADDING_PX;
                y += shelf_height + STACK_GAP_PX;
                shelf_height = 0.0;
            }
            for (unit, offset, height) in &layout.shown {
                ids.push(*unit);
                nodes.push(Rect::new(
                    x + FRAME_PAD_PX + offset.0,
                    y + FRAME_HEADER_PX + offset.1,
                    width,
                    *height,
                ));
            }
            frames.push(SceneFrame {
                rect: Rect::new(x, y, frame_width, frame_height),
                title: copy::constellation_stack_caption(stack.units.len()),
            });
            x += frame_width + STACK_GAP_PX;
            shelf_height = shelf_height.max(frame_height);
        }
        let shown: HashSet<usize> = ids.iter().copied().collect();
        let tree = ids.iter().filter_map(|unit| {
            let parent = self.walk.units.get(*unit)?.parent?;
            shown.contains(&parent).then(|| SceneEdge {
                from: parent,
                to: *unit,
                dash: dash_for(ReviewRelationKind::SymbolDefUse),
                label: Some(copy::relation_label(ReviewRelationKind::SymbolDefUse)),
                elbow: true,
            })
        });
        let cross = selected
            .into_iter()
            .flat_map(|chosen| {
                self.walk.edges.iter().filter(move |edge| edge.from == chosen || edge.to == chosen)
            })
            .filter(|edge| {
                shown.contains(&edge.from) && shown.contains(&edge.to) && !self.is_tree_edge(edge)
            })
            .map(|edge| SceneEdge {
                from: edge.from,
                to: edge.to,
                dash: dash_for(edge.kind),
                label: Some(copy::relation_label(edge.kind)),
                elbow: false,
            });
        let edges = tree.chain(cross).collect();
        Scene::new(ids, nodes, edges, frames)
    }

    pub fn fit_level(&self, viewport: Point2) -> DetailLevel {
        let fits = |level: DetailLevel| {
            self.scene(level, None).bounds.is_some_and(|bounds| {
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
    Unlinked,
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

    pub fn unlink_load(&mut self) {
        self.state = AnalysisState::Unlinked;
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
        self.constellation().map(|constellation| constellation.scene(self.level(), self.selected))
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
        let bounds = constellation.scene(level, None).bounds;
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
        let hit = self.scene().and_then(|scene| {
            hit_test(&scene.nodes, self.viewport.to_world(click))
                .and_then(|slot| scene.ids.get(slot).copied())
        });
        if let Some(unit) = hit {
            self.select(unit);
        }
    }

    fn select(&mut self, unit: usize) {
        self.selected = Some(unit);
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.reveal(unit);
        }
    }

    pub fn toggle_fold(&mut self, unit: usize) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.toggle_fold(unit);
        }
        self.clamp();
    }

    pub fn toggle_hunk(&mut self, unit: usize) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.toggle_hunk(unit);
        }
        self.clamp();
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
        self.select(target);
        if let Some(rect) = self.scene().and_then(|scene| scene.rect_of(target).copied()) {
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
