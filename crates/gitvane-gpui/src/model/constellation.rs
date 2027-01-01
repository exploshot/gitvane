use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use gpui::{SharedString, TouchPhase};
use review_analysis::{HunkWalk, WalkEdge, WalkStack, WalkUnit};
use shared_types::{DiffLine, ReviewAnalysisPage, ReviewNodeId, ReviewRelationKind};

use crate::copy;
use crate::model::ThreadBlock;
use crate::model::edge_router::{CORNER_RADIUS_PX, route_edges};
use crate::model::fit_rows::{FitRow, fit_rows};
use crate::model::node_canvas::{
    Anchor, CanvasInteraction, CardEdge, Dash, FIT_PADDING_PX, HALF, MINIMAP_MARGIN_PX,
    MINIMAP_WIDTH_PX, Point2, Rect, Scene, SceneEdge, SceneFrame, Viewport, hit_test, step_target,
};
use crate::model::review_drafts::line_in;
use crate::model::{DiffModel, Emphasis, sourced_emphases, syntax_language};
use crate::theme;
use texts::Label;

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
const OPEN_DIFF_LINES: usize = 32;
pub const CARD_FAR: (f32, f32) = (240.0, 72.0);
pub const CARD_MID: (f32, f32) = (300.0, 128.0);
pub const CARD_NEAR_WIDTH_PX: f32 = 560.0;
pub const CARD_GUTTERS: usize = 1;
const CARD_MIN_CODE_LINES: usize = 3;
pub fn near_header_px() -> f32 {
    theme::SPACE_8_PX * 2.0
        + theme::sized(theme::CANVAS_TITLE_LINE_PX) * theme::CANVAS_TITLE_MAX_LINES as f32
        + theme::sized(theme::CANVAS_META_LINE_PX) * CARD_META_ROWS
        + theme::SPACE_4_PX * CARD_BODY_GAPS
        + theme::CANVAS_PROGRESS_HEIGHT_PX
        + theme::CANVAS_CARD_BORDER_PX * 2.0
}

fn card_row_px() -> f32 {
    theme::sized(theme::ROW_H_DENSE_PX)
}

fn card_min_size() -> Point2 {
    (CARD_MID.0, near_header_px() + CARD_MIN_CODE_LINES as f32 * card_row_px())
}

fn compact_card((width, height): Point2) -> Point2 {
    (width, theme::sized(height))
}

const CARD_META_ROWS: f32 = 2.0;
const CARD_BODY_GAPS: f32 = 3.0;
const SHELF_RESERVE_PX: f32 = FIT_PADDING_PX + MINIMAP_WIDTH_PX + MINIMAP_MARGIN_PX * 2.0;
const BRANCH_DROP_PX: f32 = CARD_FAR.1 * HALF;
const RELAYOUT_EPSILON_PX: f32 = 1.0;
const TRUNK_LANE_PX: f32 = 5.0;
const TRUNK_LANES: usize = 3;
const TRUNK_STUB_PX: f32 = CORNER_RADIUS_PX + theme::CANVAS_ARROW_LENGTH_PX + TRUNK_LANE_PX;
const TRUNK_GUTTER_PX: f32 = TRUNK_STUB_PX + TRUNK_LANE_PX * TRUNK_LANES as f32;
const PIN_INSET_PX: f32 = theme::SPACE_4_PX;

const DASH_IMPORT: Dash = (8.0, 4.0);
const DASH_TEST: Dash = (3.0, 3.0);
const DASH_GENERATED: Dash = (12.0, 4.0);
const DASH_CONFIG: Dash = (2.0, 4.0);
const DASH_SIBLING: Dash = (2.0, 2.0);

pub fn diff_text(content: &str) -> Cow<'_, str> {
    let trimmed = content.trim_end_matches(['\r', '\n']);
    if trimmed.contains('\t') {
        Cow::Owned(trimmed.replace('\t', &" ".repeat(theme::DIFF_TAB_WIDTH)))
    } else {
        Cow::Borrowed(trimmed)
    }
}

pub struct CardHunk {
    pub path: String,
    pub lines: Vec<DiffLine>,
    pub emphases: Vec<Emphasis>,
    pub source_revision: u64,
}

impl CardHunk {
    pub fn new(path: &str, lines: Vec<DiffLine>, diff: &DiffModel) -> Self {
        let emphases = sourced_emphases(
            syntax_language(path),
            &lines,
            |line| diff_text(&line.content),
            |language, side| diff.cached_source(language, path, side),
        );
        Self { path: path.to_owned(), lines, emphases, source_revision: diff.source_revision() }
    }
}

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
    Fit,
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
pub struct CardNote {
    pub line: i64,
    pub author: SharedString,
    pub body: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardThread {
    pub line: i64,
    pub block: Arc<ThreadBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardRows {
    pub lines: usize,
    pub notes: usize,
    pub reviewed: bool,
    pub first_note_row: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Constellation {
    last_ordinal: Option<u32>,
    walk: HunkWalk,
    fit: OnceCell<Vec<FitRow>>,
    expanded: Vec<bool>,
    open_hunks: HashSet<usize>,
    reviewed_open: HashSet<usize>,
    card_rows: HashMap<usize, CardRows>,
    sizes: HashMap<usize, Point2>,
    drawable: HashSet<String>,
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

struct Branch {
    to: usize,
    rect: Rect,
    dash: Option<Dash>,
    label: Option<Label>,
    lit: bool,
}

fn branch_y(rect: &Rect) -> f32 {
    rect.y + (rect.height * HALF).min(BRANCH_DROP_PX)
}

#[derive(Clone, Copy)]
struct LaneSpan {
    top: f32,
    bottom: f32,
    lane: usize,
}

impl LaneSpan {
    fn overlaps(&self, top: f32, bottom: f32) -> bool {
        self.top < bottom && self.bottom > top
    }
}

struct Trunk {
    from: usize,
    x: f32,
    origin: Point2,
    pin: Point2,
    side: bool,
    span: LaneSpan,
}

impl Trunk {
    fn new(
        from: usize,
        parent: Rect,
        branches: &[Branch],
        cards: &[(usize, Rect)],
        taken: &[LaneSpan],
    ) -> Self {
        let top = branches.iter().map(|branch| branch.rect.y).fold(parent.y, f32::min);
        let bottom =
            branches.iter().map(|branch| branch.rect.bottom()).fold(parent.bottom(), f32::max);
        let spanned: Vec<Rect> = cards
            .iter()
            .filter(|(unit, rect)| *unit != from && rect.y < bottom && rect.bottom() > top)
            .map(|(_, rect)| *rect)
            .collect();
        let gutter = parent.x + INDENT_PX * HALF;
        let pin = |x: f32| (x + PIN_INSET_PX, parent.bottom() + ROW_GAP_PX * HALF);
        let below = branches.iter().all(|branch| branch.rect.y >= parent.bottom());
        if below && spanned.iter().all(|rect| rect.x > gutter) {
            let origin = (gutter, parent.bottom());
            let span = LaneSpan { top, bottom, lane: 0 };
            return Self { from, x: gutter, origin, pin: pin(gutter), side: false, span };
        }
        let free = (0..TRUNK_LANES).find(|lane| {
            !taken.iter().any(|span| span.lane == *lane && span.overlaps(top, bottom))
        });
        let lane = match free {
            Some(lane) => lane,
            None => taken.len() % TRUNK_LANES,
        };
        let offset = TRUNK_STUB_PX + lane as f32 * TRUNK_LANE_PX;
        let x = spanned.iter().map(|rect| rect.x).fold(parent.x, f32::min) - offset;
        let origin = (parent.x, branch_y(&parent));
        let span = LaneSpan { top, bottom, lane };
        Self { from, x, origin, pin: pin(parent.x), side: true, span }
    }

    fn edges(
        &self,
        mut branches: Vec<Branch>,
        uses: Option<usize>,
    ) -> Vec<(SceneEdge, Vec<Point2>)> {
        let distance = |branch: &Branch| (branch_y(&branch.rect) - self.origin.1).abs();
        branches.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        let mut pin = uses.filter(|count| *count > 1).map(|count| {
            let fanout = move || copy::relation_fanout(ReviewRelationKind::SymbolDefUse, count);
            (Label::sentence(fanout), self.pin)
        });
        let (mut down, mut up): (Option<f32>, Option<f32>) = (None, None);
        branches
            .into_iter()
            .map(|branch| {
                let y = branch_y(&branch.rect);
                let above = y < self.origin.1;
                let reach = if above { &mut up } else { &mut down };
                let start = if branch.lit { None } else { *reach };
                *reach = Some(if above { y + CORNER_RADIUS_PX } else { y - CORNER_RADIUS_PX });
                let (top, lead) = match start {
                    Some(top) => (top, None),
                    None => (self.origin.1, self.side.then_some(self.origin)),
                };
                let route = lead
                    .into_iter()
                    .chain([(self.x, top), (self.x, y), (branch.rect.x, y)])
                    .collect();
                let pinned = if branch.dash.is_none() { pin.take() } else { None };
                let (label, pinned) = match pinned {
                    Some((text, at)) => (Some(text), Some(at)),
                    None => (branch.label, None),
                };
                let edge = SceneEdge {
                    from: self.from,
                    to: branch.to,
                    dash: branch.dash,
                    label,
                    pinned,
                    lit: branch.lit,
                    directed: true,
                };
                (edge, route)
            })
            .collect()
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
        let mut constellation = Self::default();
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
        self.fit = OnceCell::new();
        self.expanded.push(self.walk.units.len() <= OPEN_UNFOLDED_MAX_UNITS);
        self.walk.units.len() > first
    }

    pub fn nodes(&self) -> &[WalkUnit] {
        &self.walk.units
    }

    pub fn fit_rows(&self) -> &[FitRow] {
        self.fit.get_or_init(|| fit_rows(&self.walk))
    }

    pub fn stacks(&self) -> &[WalkStack] {
        &self.walk.stacks
    }

    pub fn order(&self) -> &[usize] {
        &self.walk.order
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

    pub fn detailed(&self, unit: usize, level: DetailLevel, selected: Option<usize>) -> bool {
        let drawable =
            self.walk.units.get(unit).is_some_and(|node| self.drawable.contains(&node.path));
        drawable && (level == DetailLevel::Near || selected == Some(unit) || self.hunk_open(unit))
    }

    pub fn hunk_open(&self, unit: usize) -> bool {
        self.open_hunks.contains(&unit)
    }

    pub fn set_card_rows(&mut self, rows: HashMap<usize, CardRows>) -> bool {
        let changed = self.card_rows != rows;
        self.reviewed_open.retain(|unit| rows.get(unit).is_none_or(|row| row.reviewed));
        self.card_rows = rows;
        changed
    }

    fn note_height(&self, unit: usize) -> f32 {
        self.card_rows.get(&unit).map_or(0, |rows| rows.notes) as f32 * card_row_px()
    }

    pub fn set_card_size(&mut self, unit: usize, size: Point2) -> bool {
        self.sizes.insert(unit, size) != Some(size)
    }

    pub fn reset_card_size(&mut self, unit: usize) -> bool {
        self.sizes.remove(&unit).is_some()
    }

    pub fn card_of_line(&self, path: &str, line: i64) -> Option<usize> {
        self.walk.units.iter().position(|unit| {
            unit.path == path && unit.lines.is_some_and(|range| line_in(range, line))
        })
    }

    pub fn is_reviewed(&self, unit: usize) -> bool {
        self.card_rows.get(&unit).is_some_and(|rows| rows.reviewed)
    }

    pub fn folded(&self, unit: usize) -> bool {
        self.is_reviewed(unit) && !self.reviewed_open.contains(&unit)
    }

    pub fn toggle_reviewed_fold(&mut self, unit: usize) -> bool {
        if !self.is_reviewed(unit) {
            return false;
        }
        if !self.reviewed_open.remove(&unit) {
            self.reviewed_open.insert(unit);
        }
        true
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
                DetailLevel::Mid => compact_card(CARD_MID),
                _ => compact_card(CARD_FAR),
            };
        }
        if self.folded(unit) {
            let width = self.sizes.get(&unit).map_or(CARD_NEAR_WIDTH_PX, |size| size.0);
            return (width, near_header_px());
        }
        if let Some(size) = self.sizes.get(&unit) {
            return (size.0, size.1 + self.note_height(unit));
        }
        let measured = self.card_rows.get(&unit);
        let total = measured.map_or_else(|| Self::hunk_rows(node), |rows| rows.lines.max(1));
        let shown = total.min(if self.hunk_open(unit) { OPEN_DIFF_LINES } else { NEAR_DIFF_LINES });
        let control = usize::from(total > NEAR_DIFF_LINES);
        let notes = measured.map_or(0, |rows| rows.notes);
        (CARD_NEAR_WIDTH_PX, near_header_px() + (shown + control + notes) as f32 * card_row_px())
    }

    pub fn reveal(&mut self, unit: usize) {
        let Some(stack) = self.stack_of(unit) else {
            return;
        };
        if let Some(open) = self.expanded.get_mut(stack) {
            *open = true;
        }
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
        let gutter = if count > 1 { TRUNK_GUTTER_PX } else { 0.0 };
        let mut shown = Vec::with_capacity(count);
        let (mut right, mut top) = (0.0f32, 0.0f32);
        for unit in stack.units.iter().take(count) {
            let Some(node) = self.walk.units.get(*unit) else {
                continue;
            };
            let (width, height) =
                self.card_size(*unit, node, level, self.detailed(*unit, level, selected));
            let left = gutter + node.depth as f32 * INDENT_PX;
            right = right.max(left + width);
            shown.push((*unit, (left, top), (width, height)));
            top += height + ROW_GAP_PX;
        }
        StackLayout { hunks: stack.units.len(), size: (right, (top - ROW_GAP_PX).max(0.0)), shown }
    }

    fn shelves(&self, level: DetailLevel, selected: Option<usize>, limit: f32) -> Vec<Shelf> {
        let mut shelves: Vec<Shelf> = Vec::new();
        for index in 0..self.walk.stacks.len() {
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
        let mut justified: Option<f32> = None;
        for (row, shelf) in shelves.iter().enumerate() {
            let gaps = shelf.stacks.len().saturating_sub(1);
            let fill = if gaps == 0 { 0.0 } else { ((limit - shelf.used) / gaps as f32).max(0.0) };
            if gaps > 0 && row + 1 < shelves.len() {
                justified = Some(justified.map_or(fill, |smallest| smallest.min(fill)));
            }
            let spread = if row + 1 == shelves.len() {
                justified.map_or(0.0, |smallest| smallest.min(fill))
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

    fn use_counts(&self, parents: &BTreeMap<usize, Vec<Branch>>) -> HashMap<usize, usize> {
        let mut targets: HashMap<usize, HashSet<usize>> = HashMap::new();
        let children = self
            .walk
            .units
            .iter()
            .enumerate()
            .filter_map(|(unit, node)| Some((node.parent?, unit)));
        let uses = self
            .walk
            .edges
            .iter()
            .filter(|edge| {
                edge.kind == ReviewRelationKind::SymbolDefUse
                    && self.stack_of(edge.from) == self.stack_of(edge.to)
            })
            .map(|edge| (edge.from, edge.to));
        for (from, to) in children.chain(uses).filter(|(from, _)| parents.contains_key(from)) {
            targets.entry(from).or_default().insert(to);
        }
        targets.into_iter().map(|(from, to)| (from, to.len())).collect()
    }

    fn fans(
        &self,
        rects: &HashMap<usize, Rect>,
        cross: &[&WalkEdge],
        focus: &[usize],
    ) -> BTreeMap<usize, Vec<Branch>> {
        let mut fans: BTreeMap<usize, Vec<Branch>> = BTreeMap::new();
        let children = rects.iter().filter_map(|(unit, rect)| {
            let parent = self.walk.units.get(*unit)?.parent?;
            rects.contains_key(&parent).then(|| {
                (
                    parent,
                    Branch {
                        to: *unit,
                        rect: *rect,
                        dash: None,
                        label: None,
                        lit: focus.contains(unit),
                    },
                )
            })
        });
        let inside = cross.iter().filter_map(|edge| {
            let rect = rects.get(&edge.to)?;
            let label = (edge.kind != ReviewRelationKind::SymbolDefUse)
                .then(|| Label::from(copy::relation_label(edge.kind)));
            Some((
                edge.from,
                Branch { to: edge.to, rect: *rect, dash: dash_for(edge.kind), label, lit: false },
            ))
        });
        for (from, branch) in children.chain(inside) {
            fans.entry(from).or_default().push(branch);
        }
        fans
    }

    pub fn scene(&self, level: DetailLevel, selected: Option<usize>, width: f32) -> Scene {
        let Placement { ids, nodes, frames } = self.place(level, selected, width);
        let rects: HashMap<usize, Rect> = ids.iter().copied().zip(nodes.iter().copied()).collect();
        let next = step_target(self.order(), selected, 1);
        let focus: Vec<usize> = selected.into_iter().chain(next).collect();
        let (inside, outside): (Vec<&WalkEdge>, Vec<&WalkEdge>) = selected
            .into_iter()
            .flat_map(|chosen| {
                self.walk.edges.iter().filter(move |edge| edge.from == chosen || edge.to == chosen)
            })
            .filter(|edge| {
                rects.contains_key(&edge.from)
                    && rects.contains_key(&edge.to)
                    && !self.is_tree_edge(edge)
            })
            .partition(|edge| self.stack_of(edge.from) == self.stack_of(edge.to));
        let fans = self.fans(&rects, &inside, &focus);
        let uses = self.use_counts(&fans);
        let mut column: HashMap<usize, Vec<(usize, Rect)>> = HashMap::new();
        for (unit, rect) in ids.iter().copied().zip(nodes.iter().copied()) {
            if let Some(stack) = self.stack_of(unit) {
                column.entry(stack).or_default().push((unit, rect));
            }
        }
        let mut edges = Vec::new();
        let mut routes = Vec::new();
        let mut lanes: HashMap<usize, Vec<LaneSpan>> = HashMap::new();
        for (from, branches) in fans {
            let (Some(parent), Some(stack)) = (rects.get(&from), self.stack_of(from)) else {
                continue;
            };
            let Some(cards) = column.get(&stack) else {
                continue;
            };
            let taken = lanes.entry(stack).or_default();
            let trunk = Trunk::new(from, *parent, &branches, cards, taken);
            if trunk.side {
                taken.push(trunk.span);
            }
            for (edge, route) in trunk.edges(branches, uses.get(&from).copied()) {
                edges.push(edge);
                routes.push(Some(route));
            }
        }
        let slots: HashMap<usize, usize> =
            ids.iter().enumerate().map(|(slot, unit)| (*unit, slot)).collect();
        let pairs: Vec<(usize, usize)> = outside
            .iter()
            .filter_map(|edge| Some((*slots.get(&edge.from)?, *slots.get(&edge.to)?)))
            .collect();
        routes.extend(route_edges(&nodes, &pairs));
        edges.extend(outside.iter().map(|edge| SceneEdge {
            from: edge.from,
            to: edge.to,
            dash: dash_for(edge.kind),
            label: Some(copy::relation_label(edge.kind).into()),
            pinned: None,
            lit: false,
            directed: true,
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

#[derive(Debug, Clone, PartialEq)]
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
    opened: Option<usize>,
    hand_moved: bool,
    fit_pending: bool,
    streaming: bool,
    drawable: HashSet<String>,
    kept_sizes: HashMap<(String, String), Point2>,
    scene: Option<Scene>,
    pending_reveal: Option<usize>,
    focus_gesture: bool,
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
            opened: None,
            hand_moved: false,
            fit_pending: false,
            streaming: false,
            drawable: HashSet::new(),
            kept_sizes: HashMap::new(),
            scene: None,
            pending_reveal: None,
            focus_gesture: false,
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
        if let AnalysisState::Ready(constellation) = &mut self.state {
            self.kept_sizes.extend(constellation.nodes().iter().enumerate().filter_map(
                |(index, node)| {
                    constellation
                        .sizes
                        .get(&index)
                        .map(|size| ((node.file_id.clone(), node.id.clone()), *size))
                },
            ));
        }
        self.state = AnalysisState::Loading;
        self.streaming = true;
        self.scene = None;
        self.pending_reveal = None;
    }

    pub fn receive(&mut self, pages: &[ReviewAnalysisPage]) {
        let mut grew = false;
        for page in pages {
            match &mut self.state {
                AnalysisState::Ready(constellation) => grew |= constellation.append(page),
                AnalysisState::Loading => {
                    if let Some(mut constellation) =
                        Constellation::build(std::slice::from_ref(page))
                    {
                        constellation.drawable = self.drawable.clone();
                        self.state = AnalysisState::Ready(Box::new(constellation));
                        self.selected = None;
                        self.opened = None;
                        self.fit_pending = true;
                    }
                }
                AnalysisState::Idle
                | AnalysisState::Absent
                | AnalysisState::Failed
                | AnalysisState::Unlinked => {}
            }
        }
        if !self.kept_sizes.is_empty()
            && let AnalysisState::Ready(constellation) = &mut self.state
        {
            for (index, node) in constellation.walk.units.iter().enumerate() {
                if let Some(size) = self.kept_sizes.remove(&(node.file_id.clone(), node.id.clone()))
                {
                    constellation.sizes.insert(index, size);
                }
            }
        }
        self.relayout_if(grew);
    }

    pub fn set_drawable(&mut self, drawable: HashSet<String>) {
        self.drawable = drawable;
        self.apply_drawable();
    }

    pub fn extend_drawable(&mut self, drawable: HashSet<String>) {
        self.drawable.extend(drawable);
        self.apply_drawable();
    }

    fn apply_drawable(&mut self) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.drawable = self.drawable.clone();
        }
        if !self.hand_moved && self.selected.is_none() && self.opened.is_none() {
            self.fit_pending = true;
        } else if self.scene.is_some() {
            self.rebuild();
            self.clamp();
        }
    }

    pub fn set_card_rows(&mut self, rows: HashMap<usize, CardRows>) {
        self.update_ready(|constellation| constellation.set_card_rows(rows));
        self.resolve_reveal();
    }

    pub fn finish_load(&mut self) {
        self.kept_sizes.clear();
        self.streaming = false;
        if self.state == AnalysisState::Loading {
            self.state = AnalysisState::Absent;
        }
    }

    pub fn fail_load(&mut self) {
        self.streaming = false;
        self.state = AnalysisState::Failed;
        self.scene = None;
        self.pending_reveal = None;
    }

    pub fn unlink_load(&mut self) {
        self.streaming = false;
        self.state = AnalysisState::Unlinked;
        self.scene = None;
        self.pending_reveal = None;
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

    pub fn zoom_percent(&self) -> u8 {
        Viewport { scale: self.zoom, ..self.viewport }.zoom_percent()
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
        self.hand_moved = false;
        self.rebuild();
        self.fit_pending = false;
        if let Some(bounds) = self.scene.as_ref().and_then(|scene| scene.bounds) {
            self.viewport.fit(bounds);
        }
    }

    fn open_frame(&self) -> Option<Rect> {
        let scene = self.scene.as_ref()?;
        let center = scene.rect_of(self.opened?)?.center();
        scene.frames.iter().map(|frame| frame.rect).find(|rect| rect.contains(center))
    }

    fn fits(&self, frame: Rect) -> bool {
        frame.width <= self.viewport.size.0 - FIT_PADDING_PX * 2.0
    }

    pub fn fit_width(&mut self) {
        if self.opened.is_none() {
            self.fit();
            return;
        }
        self.hand_moved = false;
        for level in [DetailLevel::Near, DetailLevel::Mid, DetailLevel::Far] {
            self.zoom = level.zoom();
            self.rebuild();
            if self.open_frame().is_some_and(|frame| self.fits(frame)) {
                break;
            }
        }
        if let Some(frame) = self.open_frame() {
            self.viewport.fit(frame);
        }
        self.clamp();
    }

    fn auto_fit(&mut self) -> bool {
        let crowded = !self.hand_moved && self.open_frame().is_some_and(|frame| !self.fits(frame));
        if crowded {
            self.fit_width();
        } else {
            self.clamp();
        }
        crowded
    }

    pub fn pan(&mut self, (dx, dy): Point2) {
        self.hand_moved = true;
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
        self.hand_moved = true;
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

    pub fn pinch(&mut self, delta: f32, pointer: Point2, phase: Option<TouchPhase>) {
        let card = self.card_at(pointer);
        let gesture = phase.is_some();
        let mut focused = std::mem::take(&mut self.focus_gesture) && gesture;
        match card {
            Some(unit) if delta > 0.0 && self.level() != DetailLevel::Near => {
                self.zoom_to(DetailLevel::Near.zoom(), pointer);
                self.select(unit);
                focused = gesture;
            }
            Some(_) if delta < 0.0 && self.level() == DetailLevel::Near => {
                if !focused {
                    self.zoom_step(-1, pointer);
                }
            }
            _ => self.zoom_to(self.zoom * (1.0 + delta), pointer),
        }
        self.focus_gesture =
            focused && !matches!(phase, Some(TouchPhase::Ended | TouchPhase::Cancelled));
    }

    fn card_at(&self, point: Point2) -> Option<usize> {
        let scene = self.scene.as_ref()?;
        let slot = hit_test(&scene.nodes, self.viewport.to_world(point))?;
        scene.ids.get(slot).copied()
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
    }

    pub fn begin_resize(&mut self, unit: usize, edge: CardEdge, at: Point2) {
        if let Some(rect) = self.scene.as_ref().and_then(|scene| scene.rect_of(unit)) {
            self.interaction.begin_resize(unit, edge, at, (rect.width, rect.height));
        }
    }

    pub fn reset_card_size(&mut self, unit: usize) {
        self.update_ready(|constellation| constellation.reset_card_size(unit));
    }

    pub fn toggle_reviewed_fold(&mut self, unit: usize) {
        self.update_ready(|constellation| constellation.toggle_reviewed_fold(unit));
    }

    fn resize_card(&mut self, unit: usize, size: Point2) {
        let max = self.viewport.size;
        let notes =
            self.constellation().map_or(0.0, |constellation| constellation.note_height(unit));
        let size = (
            size.0.min(max.0).max(card_min_size().0),
            (size.1.min(max.1) - notes).max(card_min_size().1),
        );
        self.update_ready(|constellation| constellation.set_card_size(unit, size));
    }

    fn update_ready(&mut self, update: impl FnOnce(&mut Constellation) -> bool) {
        let changed = match &mut self.state {
            AnalysisState::Ready(constellation) => update(constellation),
            _ => false,
        };
        self.relayout_if(changed);
    }

    fn relayout_if(&mut self, changed: bool) {
        if changed && self.scene.is_some() {
            self.rebuild();
            self.clamp();
        }
    }

    pub fn drag_to(&mut self, point: Point2) {
        if let Some((unit, size)) = self.interaction.resize_to(point) {
            self.resize_card(unit, size);
        } else if let Some(delta) = self.interaction.drag_to(point) {
            self.pan(delta);
        }
    }

    pub fn end_drag(&mut self) {
        let Some(click) = self.interaction.end() else {
            return;
        };
        if let Some(unit) = self.card_at(click) {
            self.select(unit);
        }
    }

    fn stack_of(&self, unit: Option<usize>) -> Option<usize> {
        self.constellation()?.stack_of(unit?)
    }

    fn enter(&mut self, unit: usize) -> bool {
        let entered = self.stack_of(Some(unit)) != self.stack_of(self.opened);
        self.opened = Some(unit);
        entered
    }

    fn select(&mut self, unit: usize) -> bool {
        if self.selected != Some(unit) {
            self.pending_reveal = None;
        }
        self.selected = Some(unit);
        let entered = self.enter(unit);
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.reveal(unit);
        }
        self.rebuild();
        let fitted = entered && self.auto_fit();
        let target = self.scene.as_ref().and_then(|scene| scene.rect_of(unit).copied());
        if let (true, Some(rect)) = (fitted, target) {
            let across = self.viewport.pan.0;
            self.viewport.center_on(rect);
            self.viewport.pan.0 = across;
            self.clamp();
        }
        fitted
    }

    pub fn toggle_fold(&mut self, unit: usize) {
        let AnalysisState::Ready(constellation) = &mut self.state else {
            return;
        };
        constellation.toggle_fold(unit);
        let stack = constellation.stack_of(unit);
        let open =
            stack.and_then(|index| constellation.expanded.get(index)).is_some_and(|open| *open);
        if open {
            self.enter(unit);
        } else if self.stack_of(self.opened) == stack {
            self.opened = None;
        }
        self.rebuild();
        self.auto_fit();
    }

    pub fn toggle_hunk(&mut self, unit: usize) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            constellation.toggle_hunk(unit);
        }
        self.rebuild();
        self.clamp();
    }

    pub fn reveal_notes(&mut self, unit: usize) {
        if let AnalysisState::Ready(constellation) = &mut self.state {
            if !constellation.hunk_open(unit) {
                constellation.toggle_hunk(unit);
            }
            if constellation.is_reviewed(unit) {
                constellation.reviewed_open.insert(unit);
            }
        }
        self.zoom = self.zoom.max(ZOOM_MID);
        self.select(unit);
        self.pending_reveal = Some(unit);
    }

    fn resolve_reveal(&mut self) {
        let Some(unit) = self.pending_reveal else {
            return;
        };
        let first_note_row = match self.constellation().and_then(|c| c.card_rows.get(&unit)) {
            Some(rows) => rows.first_note_row,
            None => return,
        };
        self.pending_reveal = None;
        if let Some(rect) = self.scene.as_ref().and_then(|scene| scene.rect_of(unit).copied()) {
            let row = card_row_px();
            let top = rect.y + near_header_px() + first_note_row as f32 * row;
            self.viewport.center_on(Rect::new(rect.x, top, rect.width, row));
            self.clamp();
        }
    }

    pub fn jump_to(&mut self, world: Point2) {
        let half = (self.viewport.size.0 * HALF, self.viewport.size.1 * HALF);
        self.hand_moved = true;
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
        self.go_to(target);
    }

    pub fn advance_past(&mut self, unit: usize, complete: impl Fn(&[ReviewNodeId]) -> bool) {
        let AnalysisState::Ready(constellation) = &mut self.state else {
            return;
        };
        let reviewed = constellation.nodes().get(unit).is_some_and(|node| complete(&node.nodes));
        if let Some(rows) = constellation.card_rows.get_mut(&unit) {
            rows.reviewed |= reviewed;
        }
        let order = constellation.order();
        let Some(position) = order.iter().position(|candidate| *candidate == unit) else {
            return;
        };
        let nodes = constellation.nodes();
        let target = order
            .iter()
            .skip(position + 1)
            .copied()
            .find(|candidate| nodes.get(*candidate).is_some_and(|node| !complete(&node.nodes)));
        if let Some(target) = target {
            self.go_to(target);
        }
    }

    fn go_to(&mut self, target: usize) {
        self.zoom = self.zoom.max(ZOOM_MID);
        if self.select(target) {
            return;
        }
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
