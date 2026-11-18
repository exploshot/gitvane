use std::collections::{BTreeMap, HashMap, HashSet};

use review_analysis::{HunkWalk, WalkEdge, WalkStack, WalkUnit};
use shared_types::{ReviewAnalysisPage, ReviewRelationKind};

use crate::copy;
use crate::model::edge_router::{CORNER_RADIUS_PX, route_edges};
use crate::model::node_canvas::{
    Anchor, CanvasInteraction, Dash, FIT_PADDING_PX, HALF, MINIMAP_MARGIN_PX, MINIMAP_WIDTH_PX,
    Point2, Rect, Scene, SceneEdge, SceneFrame, Viewport, hit_test, step_target,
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
pub const OPEN_UNFOLDED_MAX_UNITS: usize = 40;
pub const NEAR_DIFF_LINES: usize = 16;
pub const STACK_PAGE_SIZE: usize = 40;
pub const CARD_FAR: (f32, f32) = (240.0, 72.0);
pub const CARD_MID: (f32, f32) = (300.0, 128.0);
pub const CARD_NEAR_WIDTH_PX: f32 = 560.0;
pub const NEAR_HEADER_PX: f32 = theme::CANVAS_CARD_PADDING_PX * 2.0
    + theme::CANVAS_TITLE_LINE_PX * theme::CANVAS_TITLE_MAX_LINES as f32
    + theme::CANVAS_META_LINE_PX * CARD_META_ROWS
    + theme::CANVAS_CARD_GAP_PX * CARD_BODY_GAPS
    + theme::CANVAS_PROGRESS_HEIGHT_PX
    + theme::CANVAS_CARD_BORDER_PX * 2.0;
const CARD_META_ROWS: f32 = 2.0;
const CARD_BODY_GAPS: f32 = 3.0;
const SHELF_RESERVE_PX: f32 = FIT_PADDING_PX + MINIMAP_WIDTH_PX + MINIMAP_MARGIN_PX * 2.0;
const BRANCH_DROP_PX: f32 = CARD_FAR.1 * HALF;
const RELAYOUT_EPSILON_PX: f32 = 1.0;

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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Constellation {
    last_ordinal: Option<u32>,
    walk: HunkWalk,
    progress: Vec<NodeProgress>,
    expanded: Vec<bool>,
    open_hunks: HashSet<usize>,
    visible_stacks: usize,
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

struct Placement {
    ids: Vec<usize>,
    nodes: Vec<Rect>,
    frames: Vec<SceneFrame>,
}

struct StackLayout {
    hunks: usize,
    shown: Vec<(usize, Point2, Point2)>,
    size: Point2,
}

impl StackLayout {
    fn frame(&self) -> Point2 {
        (self.size.0 + FRAME_PAD_PX * 2.0, FRAME_HEADER_PX + self.size.1 + FRAME_PAD_PX)
    }
}

struct Shelf {
    stacks: Vec<StackLayout>,
    used: f32,
    height: f32,
}

impl Constellation {
    pub fn build(pages: &[ReviewAnalysisPage]) -> Option<Self> {
        let mut ordered: Vec<&ReviewAnalysisPage> = pages.iter().collect();
        ordered.sort_by_key(|page| page.ordinal);
        let mut constellation = Self { visible_stacks: STACK_PAGE_SIZE, ..Self::default() };
        for page in ordered {
            constellation.append(page);
        }
        (!constellation.walk.units.is_empty()).then_some(constellation)
    }

    pub fn append(&mut self, page: &ReviewAnalysisPage) -> bool {
        if self.last_ordinal.is_some_and(|last| page.ordinal <= last) {
            return false;
        }
        self.last_ordinal = Some(page.ordinal);
        let first = self.walk.units.len();
        self.walk.extend(page);
        self.progress.extend(
            self.walk.units[first..]
                .iter()
                .map(|unit| NodeProgress { reviewed: 0, total: unit.sections.max(1) }),
        );
        self.expanded.push(self.walk.units.len() <= OPEN_UNFOLDED_MAX_UNITS);
        self.walk.stacks.len() <= self.visible_stacks && self.walk.units.len() > first
    }

    pub fn nodes(&self) -> &[WalkUnit] {
        &self.walk.units
    }

    pub fn stacks(&self) -> &[WalkStack] {
        &self.walk.stacks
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

    pub fn hidden_stacks(&self) -> usize {
        self.walk.stacks.len().saturating_sub(self.visible_stacks)
    }

    pub fn shown_stacks(&self) -> usize {
        self.walk.stacks.len().min(self.visible_stacks)
    }

    pub fn show_more_stacks(&mut self) {
        self.visible_stacks += STACK_PAGE_SIZE;
    }

    pub fn detailed(&self, unit: usize, level: DetailLevel, selected: Option<usize>) -> bool {
        level == DetailLevel::Near || selected == Some(unit) || self.hunk_open(unit)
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

    fn card_size(
        &self,
        unit: usize,
        node: &WalkUnit,
        level: DetailLevel,
        detailed: bool,
    ) -> Point2 {
        if !detailed {
            return match level {
                DetailLevel::Mid => CARD_MID,
                _ => CARD_FAR,
            };
        }
        let total = Self::hunk_rows(node);
        let shown = if self.hunk_open(unit) { total } else { total.min(NEAR_DIFF_LINES) };
        let control = usize::from(total > NEAR_DIFF_LINES);
        (CARD_NEAR_WIDTH_PX, NEAR_HEADER_PX + (shown + control) as f32 * theme::DIFF_ROW_HEIGHT_PX)
    }

    pub fn reveal(&mut self, unit: usize) {
        let Some(stack) = self.stack_of(unit) else {
            return;
        };
        if let Some(open) = self.expanded.get_mut(stack) {
            *open = true;
        }
        self.visible_stacks = self.visible_stacks.max(stack + 1);
    }

    fn stack_layout(
        &self,
        index: usize,
        level: DetailLevel,
        selected: Option<usize>,
    ) -> StackLayout {
        let Some(stack) = self.walk.stacks.get(index) else {
            return StackLayout { hunks: 0, shown: Vec::new(), size: (0.0, 0.0) };
        };
        let open = self.expanded.get(index).is_some_and(|open| *open);
        let count = if open { stack.units.len() } else { stack.units.len().min(1) };
        let mut shown = Vec::with_capacity(count);
        let (mut right, mut top) = (0.0f32, 0.0f32);
        for unit in stack.units.iter().take(count) {
            let Some(node) = self.walk.units.get(*unit) else {
                continue;
            };
            let (width, height) =
                self.card_size(*unit, node, level, self.detailed(*unit, level, selected));
            let left = node.depth as f32 * INDENT_PX;
            right = right.max(left + width);
            shown.push((*unit, (left, top), (width, height)));
            top += height + ROW_GAP_PX;
        }
        StackLayout { hunks: stack.units.len(), size: (right, (top - ROW_GAP_PX).max(0.0)), shown }
    }

    fn shelves(&self, level: DetailLevel, selected: Option<usize>, limit: f32) -> Vec<Shelf> {
        let mut shelves: Vec<Shelf> = Vec::new();
        for index in 0..self.walk.stacks.len().min(self.visible_stacks) {
            let layout = self.stack_layout(index, level, selected);
            if layout.shown.is_empty() {
                continue;
            }
            let (width, height) = layout.frame();
            match shelves.last_mut() {
                Some(shelf) if shelf.used + STACK_GAP_PX + width <= limit => {
                    shelf.used += STACK_GAP_PX + width;
                    shelf.height = shelf.height.max(height);
                    shelf.stacks.push(layout);
                }
                _ => shelves.push(Shelf { stacks: vec![layout], used: width, height }),
            }
        }
        shelves
    }

    fn place(&self, level: DetailLevel, selected: Option<usize>, width: f32) -> Placement {
        let limit = width - SHELF_RESERVE_PX;
        let shelves = self.shelves(level, selected, limit);
        let mut placement = Placement { ids: Vec::new(), nodes: Vec::new(), frames: Vec::new() };
        let mut y = PADDING_PX;
        let mut spread = 0.0f32;
        let mut justified: Option<f32> = None;
        for (row, shelf) in shelves.iter().enumerate() {
            let gaps = shelf.stacks.len().saturating_sub(1);
            let fill = if gaps == 0 { 0.0 } else { ((limit - shelf.used) / gaps as f32).max(0.0) };
            if gaps > 0 && row + 1 < shelves.len() {
                justified = Some(justified.map_or(fill, |smallest| smallest.min(fill)));
            }
            spread = if row + 1 == shelves.len() {
                justified.map_or(fill, |smallest| smallest.min(fill))
            } else {
                fill
            };
            let mut x = PADDING_PX;
            for layout in &shelf.stacks {
                for (unit, offset, (card_width, card_height)) in &layout.shown {
                    placement.ids.push(*unit);
                    placement.nodes.push(Rect::new(
                        x + FRAME_PAD_PX + offset.0,
                        y + FRAME_HEADER_PX + offset.1,
                        *card_width,
                        *card_height,
                    ));
                }
                let (frame_width, frame_height) = layout.frame();
                placement.frames.push(SceneFrame {
                    rect: Rect::new(x, y, frame_width, frame_height),
                    title: copy::constellation_stack_caption(layout.hunks),
                });
                x += frame_width + STACK_GAP_PX + spread;
            }
            y += shelf.height + STACK_GAP_PX;
        }
        placement
    }

    fn is_tree_edge(&self, edge: &WalkEdge) -> bool {
        edge.kind == ReviewRelationKind::SymbolDefUse
            && self.walk.units.get(edge.to).is_some_and(|node| node.parent == Some(edge.from))
    }

    fn bounds(&self, level: DetailLevel, selected: Option<usize>, width: f32) -> Option<Rect> {
        let Placement { ids, nodes, frames } = self.place(level, selected, width);
        Scene::new(ids, nodes, Vec::new(), frames).bounds
    }

    fn tree_edges(
        &self,
        ids: &[usize],
        nodes: &[Rect],
        selected: Option<usize>,
    ) -> Vec<(SceneEdge, Vec<Point2>)> {
        let slots: HashMap<usize, usize> =
            ids.iter().enumerate().map(|(slot, unit)| (*unit, slot)).collect();
        let mut fans: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (slot, unit) in ids.iter().enumerate() {
            let parent = self.walk.units.get(*unit).and_then(|node| node.parent);
            if let Some(from) = parent.and_then(|parent| slots.get(&parent)) {
                fans.entry(*from).or_default().push(slot);
            }
        }
        let next = step_target(self.order(), selected, 1);
        let focus: Vec<usize> = selected.into_iter().chain(next).collect();
        let mut edges = Vec::new();
        for (from, children) in fans {
            let (parent, from_unit) = (&nodes[from], &ids[from]);
            let trunk = parent.x + INDENT_PX * HALF;
            let mut label =
                Some(copy::relation_fanout(ReviewRelationKind::SymbolDefUse, children.len()));
            let mut start = parent.bottom();
            for slot in children {
                let (child, to_unit) = (&nodes[slot], &ids[slot]);
                let branch = child.y + (child.height * HALF).min(BRANCH_DROP_PX);
                let lit = focus.contains(to_unit);
                let top = if lit { parent.bottom() } else { start };
                let pinned =
                    label.is_some().then_some((trunk, parent.bottom() + ROW_GAP_PX * HALF));
                edges.push((
                    SceneEdge {
                        from: *from_unit,
                        to: *to_unit,
                        dash: None,
                        label: label.take(),
                        pinned,
                        lit,
                    },
                    vec![(trunk, top), (trunk, branch), (child.x, branch)],
                ));
                start = branch - CORNER_RADIUS_PX;
            }
        }
        edges
    }

    pub fn scene(&self, level: DetailLevel, selected: Option<usize>, width: f32) -> Scene {
        let Placement { ids, nodes, frames } = self.place(level, selected, width);
        let (mut edges, mut routes): (Vec<SceneEdge>, Vec<Option<Vec<Point2>>>) = self
            .tree_edges(&ids, &nodes, selected)
            .into_iter()
            .map(|(edge, route)| (edge, Some(route)))
            .unzip();
        let slots: HashMap<usize, usize> =
            ids.iter().enumerate().map(|(slot, unit)| (*unit, slot)).collect();
        let cross: Vec<&WalkEdge> = selected
            .into_iter()
            .flat_map(|chosen| {
                self.walk.edges.iter().filter(move |edge| edge.from == chosen || edge.to == chosen)
            })
            .filter(|edge| {
                slots.contains_key(&edge.from)
                    && slots.contains_key(&edge.to)
                    && !self.is_tree_edge(edge)
            })
            .collect();
        let pairs: Vec<(usize, usize)> = cross
            .iter()
            .filter_map(|edge| Some((*slots.get(&edge.from)?, *slots.get(&edge.to)?)))
            .collect();
        routes.extend(route_edges(&nodes, &pairs));
        edges.extend(cross.iter().map(|edge| SceneEdge {
            from: edge.from,
            to: edge.to,
            dash: dash_for(edge.kind),
            label: Some(copy::relation_label(edge.kind).to_owned()),
            pinned: None,
            lit: false,
        }));
        Scene::new(ids, nodes, edges, frames).with_routes(routes)
    }

    pub fn fit_level(&self, viewport: Point2, selected: Option<usize>) -> DetailLevel {
        let fits = |level: DetailLevel| {
            self.bounds(level, selected, viewport.0).is_some_and(|bounds| {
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
    laid_out_width: f32,
    interaction: CanvasInteraction,
    selected: Option<usize>,
    fit_pending: bool,
    streaming: bool,
    scene: Option<Scene>,
}

impl Default for ConstellationSession {
    fn default() -> Self {
        Self {
            state: AnalysisState::Idle,
            zoom: ZOOM_FAR,
            viewport: Viewport::new((0.0, 0.0)),
            laid_out_width: 0.0,
            interaction: CanvasInteraction::default(),
            selected: None,
            fit_pending: false,
            streaming: false,
            scene: None,
        }
    }
}

impl ConstellationSession {
    pub fn state(&self) -> &AnalysisState {
        &self.state
    }

    pub fn loading(&self) -> bool {
        self.streaming
    }

    fn rebuild(&mut self) {
        self.laid_out_width = self.viewport.size.0;
        self.scene = self.constellation().map(|constellation| {
            constellation.scene(self.level(), self.selected, self.viewport.size.0)
        });
    }

    pub fn begin_load(&mut self) {
        self.state = AnalysisState::Loading;
        self.streaming = true;
        self.scene = None;
    }

    pub fn receive(&mut self, pages: &[ReviewAnalysisPage]) {
        let mut grew = false;
        for page in pages {
            match &mut self.state {
                AnalysisState::Ready(constellation) => grew |= constellation.append(page),
                AnalysisState::Loading => {
                    if let Some(constellation) = Constellation::build(std::slice::from_ref(page)) {
                        self.state = AnalysisState::Ready(Box::new(constellation));
                        self.selected = None;
                        self.fit_pending = true;
                    }
                }
                AnalysisState::Idle
                | AnalysisState::Absent
                | AnalysisState::Failed
                | AnalysisState::Unlinked => {}
            }
        }
        if grew && self.scene.is_some() {
            self.rebuild();
            self.clamp();
        }
    }

    pub fn finish_load(&mut self) {
        self.streaming = false;
        if self.state == AnalysisState::Loading {
            self.state = AnalysisState::Absent;
        }
    }

    pub fn fail_load(&mut self) {
        self.streaming = false;
        self.state = AnalysisState::Failed;
        self.scene = None;
    }

    pub fn unlink_load(&mut self) {
        self.streaming = false;
        self.state = AnalysisState::Unlinked;
        self.scene = None;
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

    pub fn scene(&self) -> Option<&Scene> {
        self.scene.as_ref()
    }

    pub fn settle(&mut self, size: Point2) {
        let resized = (size.0 - self.laid_out_width).abs() > RELAYOUT_EPSILON_PX;
        self.viewport.size = size;
        if self.fit_pending && size.0 > 0.0 && size.1 > 0.0 && self.constellation().is_some() {
            self.fit();
        } else if resized && self.scene.is_some() {
            self.rebuild();
            self.clamp();
        }
    }

    pub fn fit(&mut self) {
        let Some(constellation) = self.constellation() else {
            return;
        };
        self.zoom = constellation.fit_level(self.viewport.size, self.selected).zoom();
        self.rebuild();
        self.fit_pending = false;
        if let Some(bounds) = self.scene.as_ref().and_then(|scene| scene.bounds) {
            self.viewport.fit(bounds);
        }
    }

    pub fn pan(&mut self, (dx, dy): Point2) {
        self.viewport.pan_by(dx, dy);
        self.clamp();
    }

    fn clamp(&mut self) {
        if let Some(bounds) = self.scene.as_ref().and_then(|scene| scene.bounds) {
            self.viewport.clamp(bounds);
        }
    }

    fn zoom_to(&mut self, zoom: f32, pointer: Point2) {
        let Some(before) = self.scene.as_ref() else {
            return;
        };
        let anchor = Anchor::at(&before.nodes, self.viewport.to_world(pointer));
        let previous = self.level();
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        if self.level() != previous {
            self.rebuild();
        }
        if let (Some(anchor), Some(after)) = (anchor, self.scene.as_ref())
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
        let hit = self.scene.as_ref().and_then(|scene| {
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
        self.rebuild();
    }

    pub fn toggle_fold(&mut self, unit: usize) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.toggle_fold(unit);
        }
        self.rebuild();
        self.clamp();
    }

    pub fn toggle_hunk(&mut self, unit: usize) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.toggle_hunk(unit);
        }
        self.rebuild();
        self.clamp();
    }

    pub fn show_more_stacks(&mut self) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.show_more_stacks();
        }
        self.rebuild();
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
        self.zoom = self.zoom.max(ZOOM_MID);
        self.select(target);
        if let Some(rect) = self.scene.as_ref().and_then(|scene| scene.rect_of(target).copied()) {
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
