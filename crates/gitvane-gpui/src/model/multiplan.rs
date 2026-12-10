use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use shared_errors::{Error, Result};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanBucket, MultiplanBuildWindow, MultiplanCiStatus,
    MultiplanCriticalPath, MultiplanDependency, MultiplanGraphSnapshot, MultiplanPr,
    MultiplanPrSource, MultiplanPrStatus, MultiplanQuestionState, MultiplanRankedPr,
    MultiplanReadMark, MultiplanSize, MultiplanSnapshot, ProviderPrIdentity,
};
use shared_types::stack::{Stack, StackDiscoveryState, StackListing};
use workspace_runtime::multiplan_questions::LOCAL_DECISION_ACTOR;

use gpui::Keystroke;

use super::edge_router::route_edges;
use super::flow_canvas::flow_card_height;
use super::multiplan_panel::pr_questions;
use super::node_canvas::{
    MULTIPLAN_FIT_MAX_SCALE, PanZoom, Point2, Rect, Scene, SceneEdge, SceneFrame, hit_test,
};
use super::{MultiplanApprovalView, MultiplanPanelInput, PillView, invalid, stack_label};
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
pub struct MultiplanRepositoryLabel {
    pub name: String,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanRowView {
    pub id: String,
    pub key: String,
    pub title: String,
    pub repository: MultiplanRepositoryLabel,
    pub group: String,
    pub meta: String,
    pub pills: Vec<PillView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanBoardView {
    pub title: String,
    pub action: Option<&'static str>,
    pub tone: BadgeTone,
    pub needs_you: bool,
    pub rows: Vec<MultiplanRowView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanNextView {
    pub action: &'static str,
    pub row: MultiplanRowView,
    pub why: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplanPopover {
    Window,
    Add,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowField {
    Start,
    End,
    Zone,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct WindowDraft {
    start: String,
    end: String,
    zone: String,
    days: Vec<i32>,
    enabled: bool,
}

impl WindowDraft {
    fn of(window: Option<&MultiplanBuildWindow>) -> Self {
        match window {
            Some(window) => Self {
                start: window.local_start.clone(),
                end: window.local_end.as_ref().map_or_else(String::new, Clone::clone),
                zone: window.zone.clone(),
                days: window.days.clone(),
                enabled: window.enabled,
            },
            None => Self { enabled: true, ..Self::default() },
        }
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
pub enum MultiplanAction {
    Section(MultiplanSection),
    Pick(String),
    Retry,
    EditTitle(String),
    Create,
    StackOpen,
    StackCancel,
    StackRepository(String),
    StackPick(String),
    Refresh,
    ToggleNearby(String),
    AddSelected,
    ToggleGoal,
    EditGoal(String),
    ApplyGoal,
    Popover(MultiplanPopover),
    DismissPopover,
    EditWindow(WindowField, String),
    WindowDay(i32),
    WindowEnabled,
    ApplyWindow,
    RepositoryFilter(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanGraphNodeView {
    pub row: MultiplanRowView,
    pub on_path: bool,
}

type StepColumn = Vec<MultiplanGraphNodeView>;

type GraphCell = (usize, usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiplanEdgeView {
    from: GraphCell,
    to: GraphCell,
    relates: bool,
    lit: bool,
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

pub(super) fn column_rect(column: usize, top: f32, rows: usize) -> Rect {
    Rect::new(
        column as f32 * (theme::MULTIPLAN_STEP_COLUMN_WIDTH_PX + theme::MULTIPLAN_COLUMN_GAP_PX),
        top,
        theme::MULTIPLAN_STEP_COLUMN_WIDTH_PX,
        theme::MULTIPLAN_COLUMN_HEADER_PX
            + rows as f32
                * (flow_card_height(true, theme::MULTIPLAN_LABEL_LINES) + theme::SPACE_8_PX),
    )
}

pub(super) fn cell_rect((column, row): GraphCell) -> Rect {
    let frame = column_rect(column, 0.0, row);
    Rect::new(
        frame.x,
        frame.height + theme::SPACE_8_PX,
        frame.width,
        flow_card_height(true, theme::MULTIPLAN_LABEL_LINES),
    )
}

fn flat_index(columns: &[StepColumn], (column, row): GraphCell) -> usize {
    columns.iter().take(column).map(Vec::len).sum::<usize>() + row
}

fn cell_of(columns: &[StepColumn], id: &str) -> Option<GraphCell> {
    columns.iter().enumerate().find_map(|(column, step)| {
        step.iter().position(|node| node.row.id == id).map(|row| (column, row))
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiplanGraphView {
    columns: Vec<StepColumn>,
    edges: Vec<MultiplanEdgeView>,
    scene: Scene,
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
pub struct MultiplanChoice {
    pub id: String,
    pub title: String,
    pub active: bool,
    pub items: Option<usize>,
    pub needs_you: Option<usize>,
    pub steps: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy)]
struct ProgrammeSummary {
    items: usize,
    needs_you: usize,
    steps_done: usize,
    steps_total: usize,
}

pub(super) fn needs_you_bucket(bucket: MultiplanBucket) -> bool {
    matches!(bucket, MultiplanBucket::NeedsAnswer | MultiplanBucket::NeedsApproval)
}

impl ProgrammeSummary {
    fn of(analysis: &MultiplanAnalysis) -> Self {
        let steps = analysis.snapshot.prs.iter().flat_map(|pr| &pr.steps);
        Self {
            items: analysis.board.iter().map(|group| group.pr_ids.len()).sum(),
            needs_you: analysis
                .board
                .iter()
                .filter(|group| needs_you_bucket(group.bucket))
                .map(|group| group.pr_ids.len())
                .sum(),
            steps_done: steps.clone().filter(|step| step.done).count(),
            steps_total: steps.count(),
        }
    }
}

pub fn available_stacks(listing: StackListing) -> Result<Vec<Stack>> {
    match listing.discovery_state {
        StackDiscoveryState::Available => Ok(listing.stacks),
        StackDiscoveryState::RepositoryUnavailable => {
            Err(invalid(copy::MULTIPLAN_STACKS_UNAVAILABLE))
        }
    }
}

fn bucket_style(bucket: MultiplanBucket) -> (&'static str, Option<&'static str>, BadgeTone) {
    match bucket {
        MultiplanBucket::NeedsAnswer => (
            copy::MULTIPLAN_BUCKET_NEEDS_ANSWER,
            Some(copy::MULTIPLAN_ANSWER_ACTION),
            BadgeTone::Warning,
        ),
        MultiplanBucket::NeedsApproval => (
            copy::MULTIPLAN_BUCKET_NEEDS_APPROVAL,
            Some(copy::MULTIPLAN_ACTION_APPROVE),
            BadgeTone::Accent,
        ),
        MultiplanBucket::ReadyToBuild => {
            (copy::MULTIPLAN_BUCKET_READY, Some(copy::MULTIPLAN_ACTION_VIEW), BadgeTone::Success)
        }
        MultiplanBucket::Waiting => (copy::MULTIPLAN_BUCKET_WAITING, None, BadgeTone::Neutral),
        MultiplanBucket::InProgress => {
            (copy::MULTIPLAN_BUCKET_IN_PROGRESS, Some(copy::MULTIPLAN_ACTION_VIEW), BadgeTone::Info)
        }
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
    PillView::new(label, tone)
}

fn ci_pill(ci: MultiplanCiStatus) -> PillView {
    let (label, tone) = match ci {
        MultiplanCiStatus::Green => (copy::MULTIPLAN_CI_GREEN, BadgeTone::Success),
        MultiplanCiStatus::Red => (copy::MULTIPLAN_CI_RED, BadgeTone::Danger),
        MultiplanCiStatus::Running => (copy::MULTIPLAN_CI_RUNNING, BadgeTone::Accent),
        MultiplanCiStatus::Flaky => (copy::MULTIPLAN_CI_FLAKY, BadgeTone::Warning),
        MultiplanCiStatus::Unknown => (copy::MULTIPLAN_CI_UNKNOWN, BadgeTone::Neutral),
    };
    PillView::new(label, tone)
}

fn read_mark<'a>(
    snapshot: &'a MultiplanSnapshot,
    pr: &MultiplanPr,
) -> Option<&'a MultiplanReadMark> {
    snapshot
        .read_marks
        .iter()
        .find(|mark| mark.pr_id == pr.id && mark.read_by == LOCAL_DECISION_ACTOR)
}

pub(super) fn is_read(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> bool {
    read_mark(snapshot, pr).is_some_and(|mark| mark.read_content_hash == pr.content_hash)
}

pub(super) fn read_pill(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> PillView {
    let (label, tone) = match read_mark(snapshot, pr) {
        None => (copy::MULTIPLAN_READ_UNREAD, BadgeTone::Neutral),
        Some(mark) if mark.read_content_hash == pr.content_hash => {
            (copy::MULTIPLAN_READ_READ, BadgeTone::Success)
        }
        Some(_) => (copy::MULTIPLAN_READ_CHANGED, BadgeTone::Warning),
    };
    PillView::new(label, tone)
}

fn open_questions_pill(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> Option<PillView> {
    let count = pr_questions(snapshot, pr)
        .filter(|question| question.state == MultiplanQuestionState::Open)
        .count();
    (count > 0).then(|| PillView::new(copy::multiplan_open_questions(count), BadgeTone::Accent))
}

pub(super) fn repository_label(pr: &MultiplanPr) -> MultiplanRepositoryLabel {
    let name = if pr.repository.owner.is_empty() {
        pr.repository.name.clone()
    } else {
        format!("{}/{}", pr.repository.owner, pr.repository.name)
    };
    MultiplanRepositoryLabel { name, path: pr.repository.local_path.clone() }
}

pub(super) fn missing_pr() -> Error {
    invalid(copy::MULTIPLAN_NO_PR_SELECTED)
}

fn missing_edge(id: &str) -> Error {
    Error::Validation { reason: copy::multiplan_missing_edge(id) }
}

pub(super) fn missing_pr_for(id: &str) -> Error {
    Error::Validation { reason: copy::multiplan_missing_pr(id) }
}

pub(super) fn find_pr<'a>(snapshot: &'a MultiplanSnapshot, id: &str) -> Result<&'a MultiplanPr> {
    snapshot.prs.iter().find(|pr| pr.id == id).ok_or_else(|| missing_pr_for(id))
}

fn row_view(snapshot: &MultiplanSnapshot, id: &str) -> Result<MultiplanRowView> {
    let pr = find_pr(snapshot, id)?;
    let group = snapshot
        .groups
        .iter()
        .find(|group| group.id == pr.group_id)
        .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_GROUP))?;
    let mut pills = vec![status_pill(pr.status), ci_pill(pr.ci), read_pill(snapshot, pr)];
    pills.extend(open_questions_pill(snapshot, pr));
    let repository = repository_label(pr);
    let size = match pr.size {
        MultiplanSize::S => copy::MULTIPLAN_SIZE_S,
        MultiplanSize::M => copy::MULTIPLAN_SIZE_M,
        MultiplanSize::L => copy::MULTIPLAN_SIZE_L,
    };
    let mut meta: Vec<String> = (pr.key != pr.title).then(|| pr.key.clone()).into_iter().collect();
    meta.push(size.to_owned());
    meta.extend(pr.estimated_minutes.map(copy::multiplan_minutes));
    Ok(MultiplanRowView {
        id: pr.id.clone(),
        key: pr.key.clone(),
        title: pr.title.clone(),
        repository,
        group: group.label.clone(),
        meta: meta.join(copy::MULTIPLAN_META_SEPARATOR),
        pills,
    })
}

fn board_title(snapshot: &MultiplanSnapshot, bucket: MultiplanBucket) -> String {
    match &snapshot.build_window {
        Some(window) if bucket == MultiplanBucket::ReadyToBuild && window.enabled => {
            copy::multiplan_builds(&window.local_start)
        }
        _ => bucket_style(bucket).0.to_owned(),
    }
}

fn next_view(
    snapshot: &MultiplanSnapshot,
    ranked: &MultiplanRankedPr,
    action: &'static str,
) -> Result<MultiplanNextView> {
    let why = match ranked.bucket {
        MultiplanBucket::NeedsAnswer => copy::multiplan_why_answer(ranked.reason.unblocked_count),
        MultiplanBucket::NeedsApproval => copy::multiplan_why_approve(snapshot.multiplan.revision),
        MultiplanBucket::ReadyToBuild | MultiplanBucket::Waiting | MultiplanBucket::InProgress => {
            match snapshot.build_window.as_ref().filter(|window| window.enabled) {
                Some(window) => copy::multiplan_why_window(&window.local_start),
                None => copy::MULTIPLAN_WHY_PAUSED.to_owned(),
            }
        }
    };
    Ok(MultiplanNextView { action, row: row_view(snapshot, &ranked.pr_id)?, why })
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
        any_field_contains(
            [&self.key, &self.title, &self.repository.name, &self.group],
            self.repository.path.as_ref(),
            needle,
        )
    }
}

fn any_field_contains<'a>(
    fields: impl IntoIterator<Item = &'a String>,
    path: Option<&'a String>,
    needle: &str,
) -> bool {
    fields.into_iter().chain(path).any(|field| field.to_lowercase().contains(needle))
}

pub(super) fn on_critical_edge(
    critical: Option<&MultiplanCriticalPath>,
    edge: &MultiplanDependency,
) -> bool {
    critical.is_some_and(|path| {
        path.pr_ids
            .iter()
            .zip(path.pr_ids.iter().skip(1))
            .any(|(first, next)| *first == edge.from_pr_id && *next == edge.to_pr_id)
    })
}

pub(super) fn build_steps(graph: &MultiplanGraphSnapshot) -> Vec<usize> {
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
    pub fn step_of(&self, id: &str) -> Option<usize> {
        cell_of(&self.columns, id).map(|(column, _)| column + 1)
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn nodes(&self) -> impl Iterator<Item = &MultiplanGraphNodeView> {
        self.columns.iter().flatten()
    }

    fn rect_of(&self, id: &str) -> Option<Rect> {
        let cell = cell_of(&self.columns, id)?;
        self.scene.nodes.get(flat_index(&self.columns, cell)).copied()
    }

    fn first_node(&self) -> Option<String> {
        self.columns.first()?.first().map(|node| node.row.id.clone())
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
        self.columns.get(column)?.get(row).map(|node| node.row.id.clone())
    }

    fn neighbour(&self, cell: GraphCell, movement: GraphMove) -> Option<GraphCell> {
        let rightward = movement == GraphMove::Right;
        self.edges
            .iter()
            .enumerate()
            .filter(|(index, edge)| !edge.relates && self.scene.route(*index).is_some())
            .filter_map(|(_, edge)| match rightward {
                true => (edge.from == cell).then_some(edge.to),
                false => (edge.to == cell).then_some(edge.from),
            })
            .min_by_key(|target| {
                let ahead = if rightward { target.0 >= cell.0 } else { target.0 <= cell.0 };
                (!ahead, target.0.abs_diff(cell.0) + target.1.abs_diff(cell.1))
            })
    }

    fn build(snapshot: &MultiplanSnapshot, graph: &MultiplanGraphSnapshot) -> Result<Self> {
        let critical = graph.critical_path.as_ref().filter(|path| path.minutes > 0);
        let key_of = |id: &str| {
            graph
                .nodes
                .iter()
                .find(|pr| pr.id == id)
                .map(|pr| pr.key.clone())
                .ok_or_else(|| missing_pr_for(id))
        };
        let steps = build_steps(graph);
        let nodes = graph
            .nodes
            .iter()
            .zip(&steps)
            .map(|(pr, step)| {
                let on_path =
                    critical.is_some_and(|path| path.pr_ids.iter().any(|id| id == &pr.id));
                Ok((*step, MultiplanGraphNodeView { row: row_view(snapshot, &pr.id)?, on_path }))
            })
            .collect::<Result<Vec<_>>>()?;
        let path_line = critical
            .map(|path| {
                let keys = path.pr_ids.iter().map(|id| key_of(id)).collect::<Result<Vec<_>>>()?;
                Ok::<_, Error>(copy::multiplan_critical_path(
                    &keys.join(copy::SPACED_ARROW),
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
                            .ok_or_else(|| missing_edge(id))?;
                        Ok(format!(
                            "{}{}{}",
                            key_of(&edge.from_pr_id)?,
                            copy::SPACED_ARROW,
                            key_of(&edge.to_pr_id)?
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok::<_, Error>(copy::multiplan_cycle(&edges.join(", ")))
            })
            .transpose()?;
        let columns: Vec<StepColumn> = (0..steps.len())
            .map(|step| {
                nodes
                    .iter()
                    .filter(|(node_step, _)| *node_step == step)
                    .map(|(_, node)| node.clone())
                    .collect::<Vec<_>>()
            })
            .filter(|members| !members.is_empty())
            .collect();
        let tagged = graph
            .blocking_edges
            .iter()
            .map(|edge| (edge, false))
            .chain(graph.relates_edges.iter().map(|edge| (edge, true)));
        let mut edges = Vec::new();
        for (edge, relates) in tagged {
            let cell = |id: &str| cell_of(&columns, id).ok_or_else(|| missing_pr_for(id));
            edges.push(MultiplanEdgeView {
                from: cell(&edge.from_pr_id)?,
                to: cell(&edge.to_pr_id)?,
                relates,
                lit: !relates && on_critical_edge(critical, edge),
            });
        }
        let rects: Vec<Rect> = columns
            .iter()
            .enumerate()
            .flat_map(|(column, step)| (0..step.len()).map(move |row| cell_rect((column, row))))
            .collect();
        let ends: Vec<(usize, usize)> = edges
            .iter()
            .map(|edge| (flat_index(&columns, edge.from), flat_index(&columns, edge.to)))
            .collect();
        let routes = route_edges(&rects, &ends);
        let scene_edges = edges
            .iter()
            .zip(&ends)
            .map(|(edge, (from, to))| SceneEdge {
                from: *from,
                to: *to,
                dash: edge.relates.then_some(theme::MULTIPLAN_RELATES_DASH_PX),
                label: None,
                pinned: None,
                lit: edge.lit,
                directed: !edge.relates,
            })
            .collect();
        let frames = columns
            .iter()
            .enumerate()
            .map(|(column, step)| SceneFrame {
                rect: column_rect(column, 0.0, step.len()),
                title: copy::multiplan_column_title(column + 1, step.len()),
            })
            .collect();
        let scene =
            Scene::new((0..rects.len()).collect(), rects, scene_edges, frames).with_routes(routes);
        Ok(Self { columns, edges, scene, path_line, cycle_line })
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
                let (_, action, tone) = bucket_style(group.bucket);
                Ok(MultiplanBoardView {
                    title: board_title(snapshot, group.bucket),
                    action,
                    tone,
                    needs_you: needs_you_bucket(group.bucket),
                    rows,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next = analysis
            .next
            .iter()
            .filter_map(|ranked| {
                bucket_style(ranked.bucket).1.map(|action| next_view(snapshot, ranked, action))
            })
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
    pub summary_load: MultiplanLoad,
    pub summary_retries: usize,
    summaries: BTreeMap<String, ProgrammeSummary>,
    pub section: MultiplanSection,
    multiplans: Vec<Multiplan>,
    current: Option<String>,
    analysis: Option<MultiplanAnalysisView>,
    pub(super) snapshot: Option<MultiplanSnapshot>,
    pub(super) approval_pr: Option<String>,
    confirmed: bool,
    open_pr_armed: bool,
    pub(super) busy: bool,
    composing: bool,
    creating: Rc<Cell<bool>>,
    approval: Option<MultiplanApprovalView>,
    pub(super) panel: MultiplanPanelInput,
    nearby: Vec<MultiplanPr>,
    pub(crate) nearby_loaded: bool,
    nearby_selected: BTreeSet<String>,
    nearby_query: String,
    pub(crate) popover: Option<MultiplanPopover>,
    pub(crate) goal_editing: bool,
    repository_filter: Option<String>,
    window: WindowDraft,
    goal: String,
    stack_pick: StackPick,
    pub(crate) title: String,
    query: String,
    graph_focus: Option<String>,
    pub canvas: PanZoom,
}

impl Default for MultiplanTab {
    fn default() -> Self {
        Self {
            selected: false,
            load: MultiplanLoad::Idle,
            summary_load: MultiplanLoad::Idle,
            summary_retries: 0,
            summaries: BTreeMap::new(),
            section: MultiplanSection::Overview,
            multiplans: Vec::new(),
            current: None,
            analysis: None,
            snapshot: None,
            approval_pr: None,
            confirmed: false,
            open_pr_armed: false,
            busy: false,
            composing: false,
            creating: Rc::default(),
            approval: None,
            panel: MultiplanPanelInput::default(),
            nearby: Vec::new(),
            nearby_loaded: false,
            nearby_selected: BTreeSet::new(),
            nearby_query: String::new(),
            popover: None,
            goal_editing: false,
            repository_filter: None,
            window: WindowDraft::of(None),
            goal: String::new(),
            stack_pick: StackPick::default(),
            title: String::new(),
            query: String::new(),
            graph_focus: None,
            canvas: PanZoom::with_fit_max(MULTIPLAN_FIT_MAX_SCALE),
        }
    }
}

impl MultiplanTab {
    pub(super) fn loaded_snapshot(&self) -> Result<&MultiplanSnapshot> {
        self.snapshot.as_ref().ok_or_else(|| invalid(copy::MULTIPLAN_LOAD_FAILED))
    }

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

    pub fn end_graph_drag(&mut self) -> Option<String> {
        let click = self.canvas.end_drag()?;
        let graph = &self.analysis.as_ref()?.graph;
        let slot = hit_test(&graph.scene.nodes, self.canvas.viewport().to_world(click))?;
        graph.nodes().nth(slot).map(|node| node.row.id.clone())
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

    pub fn window_field(&self, field: WindowField) -> &str {
        match field {
            WindowField::Start => &self.window.start,
            WindowField::End => &self.window.end,
            WindowField::Zone => &self.window.zone,
        }
    }

    pub fn goal(&self) -> &str {
        &self.goal
    }

    pub fn saved_goal(&self) -> Option<&str> {
        self.snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.multiplan.goal.as_deref())
            .filter(|goal| !goal.is_empty())
    }

    fn set_goal_editing(&mut self, editing: bool) {
        self.goal_editing = editing;
        self.goal = self.saved_goal().map_or_else(String::new, str::to_owned);
    }

    pub fn toggle_goal_editor(&mut self) {
        self.set_goal_editing(!self.goal_editing);
    }

    pub fn toggle_popover(&mut self, kind: MultiplanPopover) {
        self.set_popover((self.popover != Some(kind)).then_some(kind));
    }

    pub fn set_popover(&mut self, popover: Option<MultiplanPopover>) {
        self.popover = popover;
        self.window = WindowDraft::of(self.window());
    }

    pub fn goal_changed(&self) -> bool {
        let draft = self.goal.trim();
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.multiplan.goal.as_deref().map_or(!draft.is_empty(), |goal| goal != draft)
        })
    }

    pub fn set_goal(&mut self, text: String) {
        self.goal = text;
    }

    pub fn goal_request(&self) -> Result<(String, String, i64)> {
        let snapshot = self.loaded_snapshot()?;
        Ok((
            snapshot.multiplan.id.clone(),
            self.goal.trim().to_owned(),
            snapshot.multiplan.revision,
        ))
    }

    pub fn window_enabled(&self) -> bool {
        self.window.enabled
    }

    pub fn window_ready(&self) -> bool {
        !self.window.start.trim().is_empty()
            && !self.window.zone.trim().is_empty()
            && !self.window.days.is_empty()
    }

    pub fn set_window_field(&mut self, field: WindowField, text: String) {
        match field {
            WindowField::Start => self.window.start = text,
            WindowField::End => self.window.end = text,
            WindowField::Zone => self.window.zone = text,
        }
    }

    pub fn window_day(&self, day: i32) -> bool {
        self.window.days.contains(&day)
    }

    pub fn toggle_window_day(&mut self, day: i32) {
        if self.busy() {
            return;
        }
        if let Some(index) = self.window.days.iter().position(|known| *known == day) {
            self.window.days.remove(index);
        } else {
            self.window.days.push(day);
            self.window.days.sort_unstable();
        }
    }

    pub fn repository_counts(&self) -> Vec<(MultiplanRepositoryLabel, usize)> {
        let mut counts: Vec<(MultiplanRepositoryLabel, usize)> = Vec::new();
        for row in self.analysis.iter().flat_map(|view| &view.board).flat_map(|group| &group.rows) {
            match counts.iter_mut().find(|(label, _)| label.name == row.repository.name) {
                Some((_, count)) => *count += 1,
                None => counts.push((row.repository.clone(), 1)),
            }
        }
        counts
    }

    pub fn repository_filter(&self) -> Option<&str> {
        self.repository_filter.as_deref()
    }

    pub fn toggle_repository_filter(&mut self, name: &str) {
        let same = self.repository_filter.as_deref() == Some(name);
        self.repository_filter = (!same).then(|| name.to_owned());
    }

    pub fn toggle_window_enabled(&mut self) {
        self.window.enabled = !self.window.enabled;
    }

    pub fn window_request(&self) -> Result<(String, MultiplanBuildWindow, i64)> {
        let snapshot = self.loaded_snapshot()?;
        let end = self.window.end.trim();
        let window = MultiplanBuildWindow {
            multiplan_id: snapshot.multiplan.id.clone(),
            zone: self.window.zone.trim().to_owned(),
            local_start: self.window.start.trim().to_owned(),
            local_end: (!end.is_empty()).then(|| end.to_owned()),
            days: self.window.days.clone(),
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

    pub fn nearby(&self) -> Vec<(&MultiplanPr, MultiplanRepositoryLabel)> {
        let needle = self.nearby_query.trim().to_lowercase();
        self.nearby
            .iter()
            .map(|pr| (pr, repository_label(pr)))
            .filter(|(pr, repository)| {
                any_field_contains(
                    [&pr.key, &pr.title, &repository.name],
                    repository.path.as_ref(),
                    &needle,
                )
            })
            .collect()
    }

    pub fn nearby_query_is_empty(&self) -> bool {
        self.nearby_query.is_empty()
    }

    pub fn set_nearby_query(&mut self, query: String) {
        self.nearby_query = query;
        let visible: BTreeSet<String> =
            self.nearby().into_iter().map(|(pr, _)| pr.id.clone()).collect();
        self.nearby_selected.retain(|id| visible.contains(id));
    }

    pub fn picked_pr(&self) -> Option<&str> {
        self.approval_pr.as_deref()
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
        self.nearby_selected.retain(|id| self.nearby.iter().any(|pr| &pr.id == id));
    }

    pub fn nearby_checked(&self, pr_id: &str) -> bool {
        self.nearby_selected.contains(pr_id)
    }

    pub fn nearby_selected_count(&self) -> usize {
        self.nearby_selected.len()
    }

    pub fn toggle_nearby(&mut self, pr_id: String) {
        if !self.nearby_selected.remove(&pr_id) {
            self.nearby_selected.insert(pr_id);
        }
    }

    pub fn add_selected_request(&self) -> Result<(String, Vec<ProviderPrIdentity>, i64)> {
        let snapshot = self.loaded_snapshot()?;
        let identities = self
            .nearby
            .iter()
            .filter(|pr| self.nearby_selected.contains(&pr.id))
            .map(|pr| match &pr.source {
                MultiplanPrSource::Provider { identity } => Ok(identity.clone()),
                MultiplanPrSource::Local { .. } => Err(missing_pr_for(&pr.id)),
            })
            .collect::<Result<Vec<_>>>()?;
        if identities.is_empty() {
            return Err(invalid(copy::MULTIPLAN_NEEDS_SELECTION));
        }
        Ok((snapshot.multiplan.id.clone(), identities, snapshot.multiplan.revision))
    }

    pub fn window(&self) -> Option<&MultiplanBuildWindow> {
        self.snapshot.as_ref().and_then(|snapshot| snapshot.build_window.as_ref())
    }

    pub fn query_is_empty(&self) -> bool {
        self.query.is_empty()
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    fn row_visible(&self, row: &MultiplanRowView, needle: &str) -> bool {
        row.matches(needle)
            && self.repository_filter.as_deref().is_none_or(|name| row.repository.name == name)
    }

    pub fn visible_board(&self) -> Vec<MultiplanBoardView> {
        let needle = self.query.trim().to_lowercase();
        self.analysis
            .iter()
            .flat_map(|view| view.board.iter())
            .filter_map(|group| {
                let rows: Vec<_> = group
                    .rows
                    .iter()
                    .filter(|row| self.row_visible(row, &needle))
                    .cloned()
                    .collect();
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
        self.composing = false;
    }

    pub fn toggle_composing(&mut self, tab_open: bool) {
        self.composing = !(tab_open && self.composing);
        if !self.composing {
            self.close_stack_pick();
        }
    }

    pub fn composing(&self) -> bool {
        self.composing || self.is_empty()
    }

    pub fn select_approval_pr(&mut self, id: &str) -> Result<()> {
        find_pr(self.loaded_snapshot()?, id)?;
        if self.analysis.as_ref().is_some_and(|view| view.graph.contains(id)) {
            self.graph_focus = Some(id.to_owned());
        }
        self.show_approval_pr(Some(id.to_owned()))
    }

    pub fn close_approval_pr(&mut self) -> Result<()> {
        self.show_approval_pr(None)
    }

    fn show_approval_pr(&mut self, id: Option<String>) -> Result<()> {
        self.approval_pr = id;
        self.confirmed = false;
        self.open_pr_armed = false;
        self.reset_panel();
        self.rebuild_approval()
    }

    pub fn neighbours(&self) -> Option<[(String, bool); 2]> {
        let needle = self.query.trim().to_lowercase();
        let ids: Vec<&String> = self
            .analysis
            .iter()
            .flat_map(|view| &view.board)
            .flat_map(|group| &group.rows)
            .filter(|row| self.row_visible(row, &needle))
            .map(|row| &row.id)
            .collect();
        let index = ids.iter().position(|id| self.approval_pr.as_ref() == Some(*id))?;
        let last = ids.len() - 1;
        let at = |slot: usize| ids.get(slot).map(|id| (*id).clone());
        Some([
            (at(index.saturating_sub(1))?, index > 0),
            (at((index + 1).min(last))?, index < last),
        ])
    }

    pub fn toggle_confirmed(&mut self) -> Result<()> {
        self.confirmed = !self.confirmed;
        self.rebuild_approval()
    }

    pub fn arm_open_pr(&mut self) -> Result<bool> {
        let armed = self.open_pr_armed;
        self.open_pr_armed = !armed;
        self.rebuild_approval()?;
        Ok(armed)
    }

    pub fn set_busy(&mut self, busy: bool) -> Result<()> {
        self.busy = busy;
        self.open_pr_armed &= !busy;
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
                    self.open_pr_armed,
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
            .map(|multiplan| {
                let summary = self.summaries.get(&multiplan.id);
                MultiplanChoice {
                    id: multiplan.id.clone(),
                    title: multiplan.title.clone(),
                    active: self.current.as_deref() == Some(multiplan.id.as_str()),
                    items: summary.map(|summary| summary.items),
                    needs_you: summary.map(|summary| summary.needs_you),
                    steps: summary.map(|summary| (summary.steps_done, summary.steps_total)),
                }
            })
            .collect()
    }

    pub fn set_summaries(&mut self, multiplans: Vec<Multiplan>, analyses: &[MultiplanAnalysis]) {
        for analysis in analyses {
            self.summaries
                .insert(analysis.snapshot.multiplan.id.clone(), ProgrammeSummary::of(analysis));
        }
        if self.load == MultiplanLoad::Idle {
            self.multiplans = multiplans;
        }
        self.summary_load = MultiplanLoad::Loaded;
    }

    pub fn set_list(&mut self, multiplans: Vec<Multiplan>) {
        let kept = self
            .current
            .as_ref()
            .filter(|id| multiplans.iter().any(|multiplan| &multiplan.id == *id))
            .cloned();
        if kept.is_none() {
            self.clear_loaded();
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
        self.clear_loaded();
        self.busy = false;
        self.load = MultiplanLoad::Loading;
        Ok(())
    }

    fn clear_loaded(&mut self) {
        self.analysis = None;
        self.graph_focus = None;
        self.snapshot = None;
        self.approval = None;
        self.approval_pr = None;
        self.confirmed = false;
        self.open_pr_armed = false;
        self.nearby.clear();
        self.nearby_selected.clear();
        self.nearby_loaded = false;
        self.repository_filter = None;
        self.goal_editing = false;
        self.popover = None;
        self.reset_panel();
    }

    pub fn set_analysis(&mut self, analysis: &MultiplanAnalysis) -> Result<()> {
        let view = MultiplanAnalysisView::build(analysis)?;
        if self.current.as_deref() != Some(view.id.as_str()) {
            return Err(invalid(copy::MULTIPLAN_LOAD_FAILED));
        }
        let incoming = analysis.snapshot.multiplan.revision;
        if self.snapshot.as_ref().is_some_and(|held| held.multiplan.revision > incoming) {
            return Ok(());
        }
        self.summaries.insert(view.id.clone(), ProgrammeSummary::of(analysis));
        self.analysis = Some(view);
        self.revalidate_graph_focus();
        let current = &analysis.snapshot;
        let previous = self.snapshot.replace(current.clone());
        if previous.as_ref().is_none_or(|before| before.multiplan.goal != current.multiplan.goal) {
            self.set_goal_editing(false);
        }
        if previous.as_ref().is_none_or(|before| before.build_window != current.build_window) {
            self.window = WindowDraft::of(current.build_window.as_ref());
            self.popover.take_if(|open| *open == MultiplanPopover::Window);
        }
        self.approval_pr.take_if(|id| !current.prs.iter().any(|pr| &pr.id == id));
        let known = self.repository_counts();
        self.repository_filter.take_if(|name| !known.iter().any(|(label, _)| &label.name == name));
        let advanced = previous.as_ref().is_none_or(|before| before.multiplan.revision != incoming);
        self.confirmed &= !advanced;
        self.open_pr_armed &= !advanced;
        self.load = MultiplanLoad::Loaded;
        self.summary_load = MultiplanLoad::Loaded;
        self.prune_nearby();
        self.retain_open_drafts(current, advanced);
        self.rebuild_approval()
    }
}
