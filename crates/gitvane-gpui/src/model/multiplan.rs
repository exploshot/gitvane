use std::cell::Cell;
use std::rc::Rc;

use shared_errors::{Error, Result};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanBucket, MultiplanBuildWindow, MultiplanCiStatus,
    MultiplanGraphSnapshot, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestionState, MultiplanRankedPr, MultiplanSize, MultiplanSnapshot,
    ProviderPrIdentity,
};
use shared_types::stack::{Stack, StackDiscoveryState, StackListing};
use workspace_runtime::multiplan_questions::LOCAL_DECISION_ACTOR;

use gpui::Keystroke;

use super::edge_router::route_edges;
use super::node_canvas::{
    CanvasInteraction, FLOW_FIT_MAX_SCALE, HALF, MINIMAP_FIT_RESERVE_PX, Point2, Rect, Scene,
    SceneEdge, SceneFrame, Viewport,
};
use super::stack_label;
use super::{MultiplanApprovalView, MultiplanPanelInput, PillView, Vertex};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_LEFT, KEY_RIGHT, KEY_UP};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplanLoad {
    Idle,
    Loading,
    Failed,
    Loaded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanRowView {
    pub id: String,
    pub key: String,
    pub title: String,
    pub repository: String,
    pub group: String,
    pub pills: Vec<PillView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanBoardView {
    pub title: String,
    pub action: &'static str,
    pub tone: BadgeTone,
    pub rows: Vec<MultiplanRowView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanNextView {
    pub rank: usize,
    pub action: &'static str,
    pub row: MultiplanRowView,
    pub reason_line: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowField {
    Start,
    End,
    Zone,
    Days,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GoalDraft {
    text: String,
}

impl GoalDraft {
    fn of(goal: Option<&str>) -> Self {
        match goal {
            Some(goal) => Self { text: goal.to_owned() },
            None => Self { text: String::new() },
        }
    }

    fn differs_from(&self, goal: Option<&str>) -> bool {
        let draft = self.text.trim();
        match goal {
            Some(goal) => goal != draft,
            None => !draft.is_empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowDraft {
    start: String,
    end: String,
    zone: String,
    days: String,
    enabled: bool,
}

impl WindowDraft {
    fn of(window: Option<&MultiplanBuildWindow>) -> Self {
        match window {
            Some(window) => Self {
                start: window.local_start.clone(),
                end: window.local_end.as_ref().map_or_else(String::new, Clone::clone),
                zone: window.zone.clone(),
                days: window
                    .days
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(WINDOW_DAY_SEPARATOR),
                enabled: window.enabled,
            },
            None => Self {
                start: String::new(),
                end: String::new(),
                zone: String::new(),
                days: String::new(),
                enabled: true,
            },
        }
    }

    fn days(&self) -> Result<Vec<i32>> {
        self.days
            .split(WINDOW_DAY_SEPARATOR)
            .map(str::trim)
            .filter(|day| !day.is_empty())
            .map(|day| day.parse().map_err(|_| invalid(copy::MULTIPLAN_WINDOW_DAYS_INVALID)))
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
struct StackPick {
    open: bool,
    repositories: Vec<String>,
    repository: Option<String>,
    stacks: Option<Vec<Stack>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplanSection {
    Overview,
    Dependencies,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanGraphNodeView {
    pub row: MultiplanRowView,
    pub depends_on: Vec<String>,
    pub on_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanStepColumn {
    pub title: String,
    pub nodes: Vec<MultiplanGraphNodeView>,
}

type GraphCell = (usize, usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiplanEdgeView {
    from: GraphCell,
    to: GraphCell,
    relates: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphMove {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphKey {
    Move(GraphMove),
    Open,
}

impl GraphKey {
    pub fn of(keystroke: &Keystroke) -> Option<Self> {
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.shift || modifiers.platform || modifiers.alt {
            return None;
        }
        match keystroke.key.as_str() {
            KEY_LEFT => Some(Self::Move(GraphMove::Left)),
            KEY_RIGHT => Some(Self::Move(GraphMove::Right)),
            KEY_UP => Some(Self::Move(GraphMove::Up)),
            KEY_DOWN => Some(Self::Move(GraphMove::Down)),
            KEY_ENTER => Some(Self::Open),
            _ => None,
        }
    }
}

fn cell_origin((column, row): GraphCell) -> Vertex {
    (
        column as f32 * (theme::MULTIPLAN_STEP_COLUMN_WIDTH_PX + theme::MULTIPLAN_COLUMN_GAP_PX),
        theme::MULTIPLAN_COLUMN_HEADER_PX
            + theme::MULTIPLAN_NODE_GAP_PX
            + row as f32 * (theme::MULTIPLAN_NODE_HEIGHT_PX + theme::MULTIPLAN_NODE_GAP_PX),
    )
}

fn cell_rect(cell: GraphCell) -> Rect {
    let (x, y) = cell_origin(cell);
    Rect::new(x, y, theme::MULTIPLAN_STEP_COLUMN_WIDTH_PX, theme::MULTIPLAN_NODE_HEIGHT_PX)
}

fn column_rect(column: usize, rows: usize) -> Rect {
    let (x, _) = cell_origin((column, 0));
    let stride = theme::MULTIPLAN_NODE_HEIGHT_PX + theme::MULTIPLAN_NODE_GAP_PX;
    Rect::new(
        x,
        0.0,
        theme::MULTIPLAN_STEP_COLUMN_WIDTH_PX,
        theme::MULTIPLAN_COLUMN_HEADER_PX + theme::MULTIPLAN_NODE_GAP_PX + rows as f32 * stride,
    )
}

fn flat_index(columns: &[MultiplanStepColumn], (column, row): GraphCell) -> usize {
    columns.iter().take(column).map(|step| step.nodes.len()).sum::<usize>() + row
}

fn cell_of(columns: &[MultiplanStepColumn], id: &str) -> Option<GraphCell> {
    columns.iter().enumerate().find_map(|(column, step)| {
        step.nodes.iter().position(|node| node.row.id == id).map(|row| (column, row))
    })
}

#[derive(Debug, Clone)]
pub struct GraphCanvas {
    viewport: Viewport,
    interaction: CanvasInteraction,
    content: Option<Rect>,
    fitted: Option<String>,
}

impl Default for GraphCanvas {
    fn default() -> Self {
        Self {
            viewport: Viewport::new((0.0, 0.0)),
            interaction: CanvasInteraction::default(),
            content: None,
            fitted: None,
        }
    }
}

impl GraphCanvas {
    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    fn settle(&mut self, id: &str, size: Point2, content: Option<Rect>) {
        self.viewport.size = size;
        self.content = content;
        let measured = size.0 > 0.0 && size.1 > 0.0;
        if measured && content.is_some() && self.fitted.as_deref() != Some(id) {
            self.fitted = Some(id.to_owned());
            self.fit();
        }
    }

    pub fn fit(&mut self) {
        if let Some(content) = self.content {
            self.viewport.fit_scaled(content, MINIMAP_FIT_RESERVE_PX, FLOW_FIT_MAX_SCALE);
        }
    }

    fn clamp(&mut self) {
        if let Some(content) = self.content {
            self.viewport.clamp(content);
        }
    }

    fn zoom(&mut self, factor: f32, pointer: Point2) {
        self.viewport.zoom_at(factor, pointer, theme::MULTIPLAN_ZOOM_RANGE);
        self.clamp();
    }

    pub fn wheel(&mut self, delta_y: f32) {
        self.viewport.pan_by(0.0, delta_y);
        self.clamp();
    }

    pub fn pinch(&mut self, delta: f32, pointer: Point2) {
        self.zoom(1.0 + delta, pointer);
    }

    pub fn zoom_step(&mut self, direction: isize, pointer: Point2) {
        self.zoom(1.0 + direction as f32 * theme::MULTIPLAN_ZOOM_STEP, pointer);
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
    }

    pub fn drag_to(&mut self, point: Point2) {
        if let Some((dx, dy)) = self.interaction.drag_to(point) {
            self.viewport.pan_by(dx, dy);
            self.clamp();
        }
    }

    pub fn end_drag(&mut self) {
        self.interaction.end();
    }

    pub fn jump_to(&mut self, world: Point2) {
        let half = (self.viewport.size.0 * HALF, self.viewport.size.1 * HALF);
        self.viewport.keep_under(half, world);
        self.clamp();
    }

    fn reveal(&mut self, target: Rect) {
        self.viewport.reveal(target);
        self.clamp();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiplanGraphView {
    pub columns: Vec<MultiplanStepColumn>,
    edges: Vec<MultiplanEdgeView>,
    scene: Scene,
    pub linked: bool,
    pub path_line: Option<String>,
    pub cycle_line: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiplanAnalysisView {
    pub id: String,
    pub title: String,
    pub totals: String,
    pub graph: MultiplanGraphView,
    pub board: Vec<MultiplanBoardView>,
    pub next: Vec<MultiplanNextView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanNearbyView {
    pub id: String,
    pub key: String,
    pub title: String,
    pub repository: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanChoice {
    pub id: String,
    pub title: String,
    pub active: bool,
}

const WINDOW_DAY_SEPARATOR: &str = ",";

pub fn available_stacks(listing: StackListing) -> Result<Vec<Stack>> {
    match listing.discovery_state {
        StackDiscoveryState::Available => Ok(listing.stacks),
        StackDiscoveryState::RepositoryUnavailable => {
            Err(invalid(copy::MULTIPLAN_STACKS_UNAVAILABLE))
        }
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn bucket_label(bucket: MultiplanBucket) -> &'static str {
    match bucket {
        MultiplanBucket::NeedsAnswer => copy::MULTIPLAN_BUCKET_NEEDS_ANSWER,
        MultiplanBucket::NeedsApproval => copy::MULTIPLAN_BUCKET_NEEDS_APPROVAL,
        MultiplanBucket::ReadyToBuild => copy::MULTIPLAN_BUCKET_READY,
        MultiplanBucket::Waiting => copy::MULTIPLAN_BUCKET_WAITING,
        MultiplanBucket::InProgress => copy::MULTIPLAN_BUCKET_IN_PROGRESS,
    }
}

fn bucket_action(bucket: MultiplanBucket) -> &'static str {
    match bucket {
        MultiplanBucket::NeedsAnswer => copy::MULTIPLAN_ACTION_ANSWER,
        MultiplanBucket::NeedsApproval => copy::MULTIPLAN_ACTION_APPROVE,
        MultiplanBucket::ReadyToBuild | MultiplanBucket::Waiting | MultiplanBucket::InProgress => {
            copy::MULTIPLAN_ACTION_VIEW
        }
    }
}

fn bucket_tone(bucket: MultiplanBucket) -> BadgeTone {
    match bucket {
        MultiplanBucket::NeedsAnswer => BadgeTone::Warning,
        MultiplanBucket::NeedsApproval => BadgeTone::Accent,
        MultiplanBucket::ReadyToBuild => BadgeTone::Success,
        MultiplanBucket::Waiting => BadgeTone::Neutral,
        MultiplanBucket::InProgress => BadgeTone::Info,
    }
}

fn size_label(size: MultiplanSize) -> &'static str {
    match size {
        MultiplanSize::S => copy::MULTIPLAN_SIZE_S,
        MultiplanSize::M => copy::MULTIPLAN_SIZE_M,
        MultiplanSize::L => copy::MULTIPLAN_SIZE_L,
    }
}

fn status_pill(status: MultiplanPrStatus) -> PillView {
    let (label, tone) = match status {
        MultiplanPrStatus::NotStarted => (copy::MULTIPLAN_STATUS_NOT_STARTED, BadgeTone::Neutral),
        MultiplanPrStatus::WaitsYou => (copy::MULTIPLAN_STATUS_WAITS_YOU, BadgeTone::Warning),
        MultiplanPrStatus::NeedsFix => (copy::MULTIPLAN_STATUS_NEEDS_FIX, BadgeTone::Danger),
        MultiplanPrStatus::ReadyMerge => (copy::MULTIPLAN_STATUS_READY_MERGE, BadgeTone::Success),
        MultiplanPrStatus::InProgress => (copy::MULTIPLAN_STATUS_IN_PROGRESS, BadgeTone::Accent),
        MultiplanPrStatus::Merged => (copy::MULTIPLAN_STATUS_MERGED, BadgeTone::Success),
    };
    PillView { label: label.to_owned(), tone }
}

fn ci_pill(ci: MultiplanCiStatus) -> PillView {
    let (label, tone) = match ci {
        MultiplanCiStatus::Green => (copy::MULTIPLAN_CI_GREEN, BadgeTone::Success),
        MultiplanCiStatus::Red => (copy::MULTIPLAN_CI_RED, BadgeTone::Danger),
        MultiplanCiStatus::Running => (copy::MULTIPLAN_CI_RUNNING, BadgeTone::Accent),
        MultiplanCiStatus::Flaky => (copy::MULTIPLAN_CI_FLAKY, BadgeTone::Warning),
        MultiplanCiStatus::Unknown => (copy::MULTIPLAN_CI_UNKNOWN, BadgeTone::Neutral),
    };
    PillView { label: label.to_owned(), tone }
}

pub(super) fn read_pill(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> PillView {
    let mark = snapshot
        .read_marks
        .iter()
        .find(|mark| mark.pr_id == pr.id && mark.read_by == LOCAL_DECISION_ACTOR);
    let (label, tone) = match mark {
        None => (copy::MULTIPLAN_READ_UNREAD, BadgeTone::Neutral),
        Some(mark) if mark.read_content_hash == pr.content_hash => {
            (copy::MULTIPLAN_READ_READ, BadgeTone::Success)
        }
        Some(_) => (copy::MULTIPLAN_READ_CHANGED, BadgeTone::Warning),
    };
    PillView { label: label.to_owned(), tone }
}

fn open_questions_pill(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> Option<PillView> {
    let count = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.as_deref() == Some(pr.id.as_str())
                && question.state == MultiplanQuestionState::Open
        })
        .count();
    (count > 0)
        .then(|| PillView { label: copy::multiplan_open_questions(count), tone: BadgeTone::Accent })
}

fn repository_label(pr: &MultiplanPr) -> String {
    if pr.repository.owner.is_empty() {
        pr.repository.name.clone()
    } else {
        format!("{}/{}", pr.repository.owner, pr.repository.name)
    }
}

fn row_view(snapshot: &MultiplanSnapshot, id: &str) -> Result<MultiplanRowView> {
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == id)
        .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))?;
    let group = snapshot
        .groups
        .iter()
        .find(|group| group.id == pr.group_id)
        .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_GROUP))?;
    let mut pills = vec![status_pill(pr.status), ci_pill(pr.ci), read_pill(snapshot, pr)];
    pills.extend(open_questions_pill(snapshot, pr));
    Ok(MultiplanRowView {
        id: pr.id.clone(),
        key: pr.key.clone(),
        title: pr.title.clone(),
        repository: repository_label(pr),
        group: group.label.clone(),
        pills,
    })
}

fn board_title(snapshot: &MultiplanSnapshot, bucket: MultiplanBucket) -> String {
    match &snapshot.build_window {
        Some(window) if bucket == MultiplanBucket::ReadyToBuild && window.enabled => {
            copy::multiplan_builds(&window.local_start)
        }
        _ => bucket_label(bucket).to_owned(),
    }
}

fn next_view(
    snapshot: &MultiplanSnapshot,
    index: usize,
    ranked: &MultiplanRankedPr,
) -> Result<MultiplanNextView> {
    let reason = &ranked.reason;
    let mut reasons = vec![copy::multiplan_unblocks(reason.unblocked_count)];
    reasons.extend(reason.unblocked_keys.iter().cloned());
    let hidden = reason.unblocked_count.saturating_sub(reason.unblocked_keys.len());
    if hidden > 0 {
        reasons.push(copy::multiplan_extra_keys(hidden));
    }
    reasons.push(copy::multiplan_eligible(reason.eligible_descendant_count));
    reasons.push(size_label(reason.size).to_owned());
    reasons.push(match reason.estimated_minutes {
        Some(minutes) => copy::multiplan_minutes(minutes),
        None => copy::MULTIPLAN_MINUTES_UNKNOWN.to_owned(),
    });
    reasons.push(copy::multiplan_context(reason.context_switch_cost));
    Ok(MultiplanNextView {
        rank: index + 1,
        action: bucket_action(ranked.bucket),
        row: row_view(snapshot, &ranked.pr_id)?,
        reason_line: reasons.join(copy::MULTIPLAN_REASON_SEPARATOR),
    })
}

fn approved_count(snapshot: &MultiplanSnapshot) -> usize {
    snapshot
        .approvals
        .iter()
        .filter(|approval| {
            snapshot.prs.iter().any(|pr| {
                pr.id == approval.pr_id && pr.content_hash == approval.approved_content_hash
            })
        })
        .count()
}

impl MultiplanRowView {
    fn matches(&self, needle: &str) -> bool {
        [&self.key, &self.title, &self.repository, &self.group]
            .iter()
            .any(|field| field.to_lowercase().contains(needle))
    }
}

fn build_steps(graph: &MultiplanGraphSnapshot) -> Vec<usize> {
    let count = graph.nodes.len();
    let position = |id: &str| graph.nodes.iter().position(|pr| pr.id == id);
    let edges: Vec<(usize, usize)> = graph
        .blocking_edges
        .iter()
        .filter_map(|edge| position(&edge.from_pr_id).zip(position(&edge.to_pr_id)))
        .collect();
    let mut steps = vec![0; count];
    for _ in 0..count {
        let mut changed = false;
        for &(from, to) in &edges {
            let next = steps[from] + 1;
            if steps[to] < next && next < count {
                steps[to] = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    steps
}

impl MultiplanGraphView {
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn nodes(&self) -> impl Iterator<Item = &MultiplanGraphNodeView> {
        self.columns.iter().flat_map(|step| step.nodes.iter())
    }

    fn rect_of(&self, id: &str) -> Option<Rect> {
        let cell = cell_of(&self.columns, id)?;
        self.scene.nodes.get(flat_index(&self.columns, cell)).copied()
    }

    fn first_node(&self) -> Option<String> {
        self.columns.first()?.nodes.first().map(|node| node.row.id.clone())
    }

    fn contains(&self, id: &str) -> bool {
        cell_of(&self.columns, id).is_some()
    }

    fn step(&self, from: &str, movement: GraphMove) -> Option<String> {
        let cell = cell_of(&self.columns, from)?;
        let (column, row) = match movement {
            GraphMove::Left | GraphMove::Right => self.neighbour(cell, movement)?,
            GraphMove::Up => (cell.0, cell.1.checked_sub(1)?),
            GraphMove::Down => (cell.0, cell.1 + 1),
        };
        self.columns.get(column)?.nodes.get(row).map(|node| node.row.id.clone())
    }

    fn neighbour(&self, cell: GraphCell, movement: GraphMove) -> Option<GraphCell> {
        let rightward = movement == GraphMove::Right;
        self.edges
            .iter()
            .filter(|edge| !edge.relates)
            .filter_map(|edge| match rightward {
                true => (edge.from == cell).then_some(edge.to),
                false => (edge.to == cell).then_some(edge.from),
            })
            .min_by_key(|target| {
                let ahead = if rightward { target.0 >= cell.0 } else { target.0 <= cell.0 };
                (!ahead, target.0.abs_diff(cell.0) + target.1.abs_diff(cell.1))
            })
    }

    fn build(snapshot: &MultiplanSnapshot, graph: &MultiplanGraphSnapshot) -> Result<Self> {
        let key_of = |id: &str| {
            graph
                .nodes
                .iter()
                .find(|pr| pr.id == id)
                .map(|pr| pr.key.clone())
                .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))
        };
        let steps = build_steps(graph);
        let nodes = graph
            .nodes
            .iter()
            .zip(&steps)
            .map(|(pr, step)| {
                let depends_on = graph
                    .blocking_edges
                    .iter()
                    .filter(|edge| edge.to_pr_id == pr.id)
                    .map(|edge| key_of(&edge.from_pr_id))
                    .collect::<Result<Vec<_>>>()?;
                let on_path = graph
                    .critical_path
                    .as_ref()
                    .is_some_and(|path| path.pr_ids.iter().any(|id| id == &pr.id));
                Ok((
                    *step,
                    MultiplanGraphNodeView {
                        row: row_view(snapshot, &pr.id)?,
                        depends_on,
                        on_path,
                    },
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let path_line = graph
            .critical_path
            .as_ref()
            .map(|path| {
                let keys = path.pr_ids.iter().map(|id| key_of(id)).collect::<Result<Vec<_>>>()?;
                Ok::<_, Error>(copy::multiplan_critical_path(
                    &keys.join(copy::MULTIPLAN_GRAPH_ARROW),
                    path.minutes,
                ))
            })
            .transpose()?;
        let cycle_line = graph
            .blocking_cycle
            .as_ref()
            .map(|cycle| {
                let edges = cycle
                    .edge_ids
                    .iter()
                    .map(|id| {
                        let edge = graph
                            .blocking_edges
                            .iter()
                            .find(|edge| &edge.id == id)
                            .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))?;
                        Ok(format!(
                            "{}{}{}",
                            key_of(&edge.from_pr_id)?,
                            copy::MULTIPLAN_GRAPH_ARROW,
                            key_of(&edge.to_pr_id)?
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok::<_, Error>(copy::multiplan_cycle(&edges.join(", ")))
            })
            .transpose()?;
        let mut columns: Vec<MultiplanStepColumn> = Vec::new();
        for step in 0..steps.len() {
            let members: Vec<MultiplanGraphNodeView> = nodes
                .iter()
                .filter(|(node_step, _)| *node_step == step)
                .map(|(_, node)| node.clone())
                .collect();
            if !members.is_empty() {
                columns.push(MultiplanStepColumn {
                    title: copy::multiplan_build_step(columns.len() + 1),
                    nodes: members,
                });
            }
        }
        let tagged = graph
            .blocking_edges
            .iter()
            .map(|edge| (edge, false))
            .chain(graph.relates_edges.iter().map(|edge| (edge, true)));
        let mut edges = Vec::new();
        let mut critical = Vec::new();
        for (edge, relates) in tagged {
            let cell =
                |id: &str| cell_of(&columns, id).ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR));
            edges.push(MultiplanEdgeView {
                from: cell(&edge.from_pr_id)?,
                to: cell(&edge.to_pr_id)?,
                relates,
            });
            critical.push(
                !relates
                    && graph.critical_path.as_ref().is_some_and(|path| {
                        path.pr_ids.iter().zip(path.pr_ids.iter().skip(1)).any(|(first, next)| {
                            *first == edge.from_pr_id && *next == edge.to_pr_id
                        })
                    }),
            );
        }
        let rects: Vec<Rect> = columns
            .iter()
            .enumerate()
            .flat_map(|(column, step)| {
                (0..step.nodes.len()).map(move |row| cell_rect((column, row)))
            })
            .collect();
        let ends: Vec<(usize, usize)> = edges
            .iter()
            .map(|edge| (flat_index(&columns, edge.from), flat_index(&columns, edge.to)))
            .collect();
        let routes = route_edges(&rects, &ends);
        let scene_edges = edges
            .iter()
            .zip(critical)
            .zip(&ends)
            .map(|((edge, lit), (from, to))| SceneEdge {
                from: *from,
                to: *to,
                dash: edge.relates.then_some(theme::MULTIPLAN_RELATES_DASH_PX),
                label: None,
                pinned: None,
                lit,
            })
            .collect();
        let frames = columns
            .iter()
            .enumerate()
            .map(|(column, step)| SceneFrame {
                rect: column_rect(column, step.nodes.len()),
                title: step.title.clone(),
            })
            .collect();
        let scene =
            Scene::new((0..rects.len()).collect(), rects, scene_edges, frames).with_routes(routes);
        Ok(Self {
            columns,
            edges,
            scene,
            linked: !graph.blocking_edges.is_empty() || !graph.relates_edges.is_empty(),
            path_line,
            cycle_line,
        })
    }
}

impl MultiplanAnalysisView {
    pub fn build(analysis: &MultiplanAnalysis) -> Result<Self> {
        let snapshot = &analysis.snapshot;
        let board = analysis
            .board
            .iter()
            .filter(|group| !group.pr_ids.is_empty())
            .map(|group| {
                let rows = group
                    .pr_ids
                    .iter()
                    .map(|id| row_view(snapshot, id))
                    .collect::<Result<Vec<_>>>()?;
                Ok(MultiplanBoardView {
                    title: board_title(snapshot, group.bucket),
                    action: bucket_action(group.bucket),
                    tone: bucket_tone(group.bucket),
                    rows,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = analysis
            .next
            .iter()
            .enumerate()
            .map(|(index, ranked)| next_view(snapshot, index, ranked))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            id: snapshot.multiplan.id.clone(),
            title: snapshot.multiplan.title.clone(),
            graph: MultiplanGraphView::build(snapshot, &analysis.graph)?,
            totals: copy::multiplan_totals(
                snapshot.prs.len(),
                snapshot.multiplan.repository_ids.len(),
                approved_count(snapshot),
            ),
            board,
            next,
        })
    }
}

#[derive(Debug, Clone)]
pub struct MultiplanTab {
    pub selected: bool,
    pub load: MultiplanLoad,
    pub section: MultiplanSection,
    multiplans: Vec<Multiplan>,
    current: Option<String>,
    analysis: Option<MultiplanAnalysisView>,
    pub(super) snapshot: Option<MultiplanSnapshot>,
    pub(super) approval_pr: Option<String>,
    confirmed: bool,
    pub(super) busy: bool,
    creating: Rc<Cell<bool>>,
    approval: Option<MultiplanApprovalView>,
    pub(super) panel: MultiplanPanelInput,
    nearby: Vec<MultiplanPr>,
    nearby_loaded: bool,
    nearby_open: bool,
    window: WindowDraft,
    goal: GoalDraft,
    stack_pick: StackPick,
    title: String,
    query: String,
    graph_focus: Option<String>,
    pub canvas: GraphCanvas,
}

impl Default for MultiplanTab {
    fn default() -> Self {
        Self {
            selected: false,
            load: MultiplanLoad::Idle,
            section: MultiplanSection::Overview,
            multiplans: Vec::new(),
            current: None,
            analysis: None,
            snapshot: None,
            approval_pr: None,
            confirmed: false,
            busy: false,
            creating: Rc::default(),
            approval: None,
            panel: MultiplanPanelInput::default(),
            nearby: Vec::new(),
            nearby_loaded: false,
            nearby_open: false,
            window: WindowDraft::of(None),
            goal: GoalDraft::of(None),
            stack_pick: StackPick::default(),
            title: String::new(),
            query: String::new(),
            graph_focus: None,
            canvas: GraphCanvas::default(),
        }
    }
}

impl MultiplanTab {
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn analysis(&self) -> Option<&MultiplanAnalysisView> {
        self.analysis.as_ref()
    }

    pub fn approval(&self) -> Option<&MultiplanApprovalView> {
        self.approval.as_ref()
    }

    pub fn graph_focus(&self) -> Option<&str> {
        self.graph_focus.as_deref()
    }

    fn revalidate_graph_focus(&mut self) {
        let Some(view) = self.analysis.as_ref() else {
            self.graph_focus = None;
            return;
        };
        let kept = self.graph_focus.take().filter(|id| view.graph.contains(id));
        self.graph_focus = kept.or_else(|| view.graph.first_node());
    }

    pub fn move_graph_focus(&mut self, movement: GraphMove) {
        let Some(view) = self.analysis.as_ref() else {
            return;
        };
        let Some(next) =
            self.graph_focus.as_deref().and_then(|from| view.graph.step(from, movement))
        else {
            return;
        };
        if let Some(rect) = view.graph.rect_of(&next) {
            self.canvas.reveal(rect);
        }
        self.graph_focus = Some(next);
    }

    pub fn settle_graph(&mut self, size: Point2) {
        if let Some(view) = self.analysis.as_ref() {
            self.canvas.settle(&view.id, size, view.graph.scene.bounds);
        }
    }

    pub fn busy(&self) -> bool {
        self.busy || self.creating.get()
    }

    pub fn latch_create(&self) -> Rc<Cell<bool>> {
        self.creating.set(true);
        Rc::clone(&self.creating)
    }

    pub fn nearby_open(&self) -> bool {
        self.nearby_open
    }

    pub fn toggle_nearby(&mut self) {
        self.nearby_open = !self.nearby_open;
    }

    pub fn window_field(&self, field: WindowField) -> &str {
        match field {
            WindowField::Start => &self.window.start,
            WindowField::End => &self.window.end,
            WindowField::Zone => &self.window.zone,
            WindowField::Days => &self.window.days,
        }
    }

    pub fn goal(&self) -> &str {
        &self.goal.text
    }

    pub fn goal_changed(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| self.goal.differs_from(snapshot.multiplan.goal.as_deref()))
    }

    pub fn set_goal(&mut self, text: String) {
        self.goal.text = text;
    }

    pub fn goal_request(&self) -> Result<(String, String, i64)> {
        let snapshot =
            self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))?;
        Ok((
            snapshot.multiplan.id.clone(),
            self.goal.text.trim().to_owned(),
            snapshot.multiplan.revision,
        ))
    }

    pub fn window_enabled(&self) -> bool {
        self.window.enabled
    }

    pub fn window_ready(&self) -> bool {
        !self.window.start.trim().is_empty()
            && !self.window.zone.trim().is_empty()
            && !matches!(self.window.days(), Ok(days) if days.is_empty())
    }

    pub fn set_window_field(&mut self, field: WindowField, text: String) {
        match field {
            WindowField::Start => self.window.start = text,
            WindowField::End => self.window.end = text,
            WindowField::Zone => self.window.zone = text,
            WindowField::Days => self.window.days = text,
        }
    }

    pub fn toggle_window_enabled(&mut self) {
        self.window.enabled = !self.window.enabled;
    }

    pub fn window_request(&self) -> Result<(String, MultiplanBuildWindow, i64)> {
        let snapshot =
            self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))?;
        let end = self.window.end.trim();
        let window = MultiplanBuildWindow {
            multiplan_id: snapshot.multiplan.id.clone(),
            zone: self.window.zone.trim().to_owned(),
            local_start: self.window.start.trim().to_owned(),
            local_end: (!end.is_empty()).then(|| end.to_owned()),
            days: self.window.days()?,
            enabled: self.window.enabled,
        };
        Ok((snapshot.multiplan.id.clone(), window, snapshot.multiplan.revision))
    }

    pub fn stack_pick_open(&self) -> bool {
        self.stack_pick.open
    }

    pub fn open_stack_pick(&mut self, repositories: Vec<String>) {
        self.stack_pick = StackPick { open: true, repositories, ..StackPick::default() };
    }

    pub fn close_stack_pick(&mut self) {
        self.stack_pick = StackPick::default();
    }

    pub fn stack_repositories(&self) -> &[String] {
        &self.stack_pick.repositories
    }

    pub fn choose_stack_repository(&mut self, path: &str) -> Result<()> {
        if !self.stack_pick.repositories.iter().any(|known| known == path) {
            return Err(invalid(copy::MULTIPLAN_STACKS_FAILED));
        }
        self.stack_pick.repository = Some(path.to_owned());
        self.stack_pick.stacks = None;
        Ok(())
    }

    pub fn set_stack_choices(&mut self, path: &str, stacks: Vec<Stack>) {
        if self.stack_pick.repository.as_deref() == Some(path) {
            self.stack_pick.stacks = Some(stacks);
        }
    }

    pub fn stack_choices(&self) -> Option<&[Stack]> {
        self.stack_pick.stacks.as_deref()
    }

    pub fn stack_request(&self, stack_id: &str) -> Result<(String, String, String)> {
        let path = self
            .stack_pick
            .repository
            .clone()
            .ok_or_else(|| invalid(copy::MULTIPLAN_STACKS_FAILED))?;
        let stack = self
            .stack_pick
            .stacks
            .iter()
            .flatten()
            .find(|stack| stack.id.as_str() == stack_id)
            .ok_or_else(|| invalid(copy::MULTIPLAN_STACKS_FAILED))?;
        let typed = self.title.trim();
        let title = if typed.is_empty() { stack_label(stack) } else { typed.to_owned() };
        Ok((title, path, stack_id.to_owned()))
    }

    pub fn nearby_loaded(&self) -> bool {
        self.nearby_loaded
    }

    pub fn nearby(&self) -> Vec<MultiplanNearbyView> {
        self.nearby
            .iter()
            .map(|pr| MultiplanNearbyView {
                id: pr.id.clone(),
                key: pr.key.clone(),
                title: pr.title.clone(),
                repository: repository_label(pr),
            })
            .collect()
    }

    pub fn set_nearby(&mut self, nearby: Vec<MultiplanPr>) {
        self.nearby = nearby;
        self.nearby_loaded = true;
        self.prune_nearby();
    }

    fn prune_nearby(&mut self) {
        if let Some(snapshot) = &self.snapshot {
            self.nearby.retain(|pr| !snapshot.prs.iter().any(|included| included.id == pr.id));
        }
    }

    pub fn add_request(&self, pr_id: &str) -> Result<(String, ProviderPrIdentity, i64)> {
        let snapshot =
            self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))?;
        let candidate = self
            .nearby
            .iter()
            .find(|pr| pr.id == pr_id)
            .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))?;
        match &candidate.source {
            MultiplanPrSource::Provider { identity } => {
                Ok((snapshot.multiplan.id.clone(), identity.clone(), snapshot.multiplan.revision))
            }
            MultiplanPrSource::Local { .. } => Err(invalid(copy::MULTIPLAN_MISSING_PR)),
        }
    }

    pub fn window(&self) -> Option<&MultiplanBuildWindow> {
        self.snapshot.as_ref().and_then(|snapshot| snapshot.build_window.as_ref())
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn query_is_empty(&self) -> bool {
        self.query.is_empty()
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn visible_board(&self) -> Vec<MultiplanBoardView> {
        let needle = self.query.trim().to_lowercase();
        self.analysis
            .iter()
            .flat_map(|view| view.board.iter())
            .filter_map(|group| {
                let rows: Vec<_> =
                    group.rows.iter().filter(|row| row.matches(&needle)).cloned().collect();
                (!rows.is_empty()).then(|| MultiplanBoardView { rows, ..group.clone() })
            })
            .collect()
    }

    pub fn queue_total(&self) -> usize {
        self.analysis.iter().flat_map(|view| &view.board).map(|group| group.rows.len()).sum()
    }

    pub fn set_title(&mut self, title: String) {
        self.title = title;
    }

    pub fn add_created(&mut self, multiplan: Multiplan) {
        self.multiplans.push(multiplan);
        self.title.clear();
    }

    pub fn select_approval_pr(&mut self, id: &str) -> Result<()> {
        if self.analysis.as_ref().is_some_and(|view| view.graph.contains(id)) {
            self.graph_focus = Some(id.to_owned());
        }
        self.approval_pr = Some(id.to_owned());
        self.confirmed = false;
        self.reset_panel();
        self.rebuild_approval()
    }

    pub fn close_approval_pr(&mut self) -> Result<()> {
        self.approval_pr = None;
        self.confirmed = false;
        self.reset_panel();
        self.rebuild_approval()
    }

    pub fn neighbours(&self) -> (Option<String>, Option<String>) {
        let Some(prs) = self.snapshot.as_ref().map(|snapshot| &snapshot.prs) else {
            return (None, None);
        };
        let Some(index) = prs.iter().position(|pr| Some(&pr.id) == self.approval_pr.as_ref())
        else {
            return (None, None);
        };
        let previous = index.checked_sub(1).and_then(|at| prs.get(at)).map(|pr| pr.id.clone());
        (previous, prs.get(index + 1).map(|pr| pr.id.clone()))
    }

    pub fn toggle_confirmed(&mut self) -> Result<()> {
        self.confirmed = !self.confirmed;
        self.rebuild_approval()
    }

    pub fn set_busy(&mut self, busy: bool) -> Result<()> {
        self.busy = busy;
        self.rebuild_approval()
    }

    fn rebuild_approval(&mut self) -> Result<()> {
        self.approval = self
            .snapshot
            .as_ref()
            .map(|snapshot| {
                MultiplanApprovalView::build(
                    snapshot,
                    self.approval_pr.as_deref(),
                    self.confirmed,
                    self.busy,
                )
            })
            .transpose()?;
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.load == MultiplanLoad::Loaded && self.multiplans.is_empty()
    }

    pub fn choices(&self) -> Vec<MultiplanChoice> {
        self.multiplans
            .iter()
            .map(|multiplan| MultiplanChoice {
                id: multiplan.id.clone(),
                title: multiplan.title.clone(),
                active: self.current.as_deref() == Some(multiplan.id.as_str()),
            })
            .collect()
    }

    pub fn set_list(&mut self, multiplans: Vec<Multiplan>) {
        let kept = self
            .current
            .as_ref()
            .filter(|id| multiplans.iter().any(|multiplan| &multiplan.id == *id))
            .cloned();
        if kept.is_none() {
            self.analysis = None;
            self.graph_focus = None;
            self.snapshot = None;
            self.approval = None;
            self.approval_pr = None;
            self.confirmed = false;
            self.nearby.clear();
            self.nearby_loaded = false;
            self.reset_panel();
        }
        self.current = kept.or_else(|| multiplans.first().map(|multiplan| multiplan.id.clone()));
        self.multiplans = multiplans;
        self.load = MultiplanLoad::Loaded;
    }

    pub fn select(&mut self, id: &str) -> Result<()> {
        if !self.multiplans.iter().any(|multiplan| multiplan.id == id) {
            return Err(invalid(copy::MULTIPLAN_LOAD_FAILED));
        }
        self.current = Some(id.to_owned());
        self.analysis = None;
        self.graph_focus = None;
        self.snapshot = None;
        self.approval = None;
        self.approval_pr = None;
        self.confirmed = false;
        self.busy = false;
        self.nearby.clear();
        self.nearby_loaded = false;
        self.reset_panel();
        Ok(())
    }

    pub fn set_analysis(&mut self, analysis: &MultiplanAnalysis) -> Result<()> {
        let view = MultiplanAnalysisView::build(analysis)?;
        if self.current.as_deref() != Some(view.id.as_str()) {
            return Err(invalid(copy::MULTIPLAN_LOAD_FAILED));
        }
        self.analysis = Some(view);
        self.revalidate_graph_focus();
        let window_changed = self
            .snapshot
            .as_ref()
            .is_none_or(|previous| previous.build_window != analysis.snapshot.build_window);
        let goal_changed = self
            .snapshot
            .as_ref()
            .is_none_or(|previous| previous.multiplan.goal != analysis.snapshot.multiplan.goal);
        self.snapshot = Some(analysis.snapshot.clone());
        if goal_changed {
            self.goal = GoalDraft::of(analysis.snapshot.multiplan.goal.as_deref());
        }
        if window_changed {
            self.window = WindowDraft::of(analysis.snapshot.build_window.as_ref());
        }
        if !self
            .approval_pr
            .as_ref()
            .is_some_and(|id| analysis.snapshot.prs.iter().any(|pr| &pr.id == id))
        {
            self.approval_pr = None;
        }
        self.confirmed = false;
        self.prune_nearby();
        self.reset_panel();
        self.rebuild_approval()
    }
}
