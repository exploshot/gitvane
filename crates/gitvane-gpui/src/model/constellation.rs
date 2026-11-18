use review_analysis::{HunkWalk, WalkEdge, WalkStack, WalkUnit, derive_hunk_walk};
use shared_types::{ReviewAnalysisPage, ReviewRelationKind};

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

struct Slot {
    column: usize,
    row: usize,
}

struct StackLayout {
    slots: Vec<(usize, Slot)>,
    columns: usize,
    rows: usize,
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
        Some(Self { walk, progress })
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

    fn stack_layout(&self, stack: &WalkStack) -> StackLayout {
        let mut slots = Vec::with_capacity(stack.units.len());
        let mut columns = 0;
        let mut rows = 0;
        let mut shared: Option<(usize, usize)> = None;
        let mut index = 0;
        while index < stack.units.len() {
            let tree = self.walk.units[stack.units[index]].tree;
            let group: Vec<usize> = stack.units[index..]
                .iter()
                .copied()
                .take_while(|unit| self.walk.units[*unit].tree == tree)
                .collect();
            index += group.len();
            if let (&[unit], Some((column, row))) = (group.as_slice(), shared) {
                slots.push((unit, Slot { column, row }));
                shared = Some((column, row + 1));
                rows = rows.max(row + 1);
                continue;
            }
            let width =
                group.iter().fold(0, |widest, unit| widest.max(self.walk.units[*unit].depth)) + 1;
            for (row, unit) in group.iter().enumerate() {
                let column = columns + self.walk.units[*unit].depth;
                slots.push((*unit, Slot { column, row }));
            }
            shared = (group.len() == 1).then_some((columns, 1));
            columns += width;
            rows = rows.max(group.len());
        }
        StackLayout { slots, columns, rows }
    }

    pub fn scene(&self, level: DetailLevel) -> Scene {
        let (width, height) = level.card_size();
        let mut rects = vec![Rect::default(); self.walk.units.len()];
        let mut frames = Vec::with_capacity(self.walk.stacks.len());
        let top = PADDING_PX + FRAME_HEADER_PX;
        let mut left = PADDING_PX;
        for stack in &self.walk.stacks {
            let layout = self.stack_layout(stack);
            for (unit, slot) in &layout.slots {
                if let Some(rect) = rects.get_mut(*unit) {
                    *rect = Rect::new(
                        left + slot.column as f32 * (width + COLUMN_GAP_PX),
                        top + slot.row as f32 * (height + ROW_GAP_PX),
                        width,
                        height,
                    );
                }
            }
            let columns = layout.columns as f32;
            let rows = layout.rows as f32;
            let frame_width = columns * width + (columns - 1.0).max(0.0) * COLUMN_GAP_PX;
            frames.push(SceneFrame {
                rect: Rect::new(
                    left,
                    PADDING_PX,
                    frame_width,
                    FRAME_HEADER_PX + rows * height + (rows - 1.0).max(0.0) * ROW_GAP_PX,
                ),
                title: stack.title.clone(),
            });
            left += frame_width + COLUMN_GAP_PX;
        }
        let edges = self
            .walk
            .edges
            .iter()
            .map(|edge| SceneEdge {
                from: edge.from,
                to: edge.to,
                dash: dash_for(edge.kind),
                label: Some(copy::relation_label(edge.kind)),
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
