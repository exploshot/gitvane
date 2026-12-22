use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use shared_errors::{Error, Result};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanBucket, MultiplanBuildWindow, MultiplanCiStatus,
    MultiplanCriticalPath, MultiplanDependency, MultiplanFailure, MultiplanGraphSnapshot,
    MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestionState, MultiplanReadMark,
    MultiplanSnapshot, MultiplanStanding, MultiplanStandingState, ProviderPrIdentity,
};
use shared_types::stack::{Stack, StackDiscoveryState, StackListing};
use workspace_runtime::multiplan::{reached, standings};
use workspace_runtime::multiplan_questions::LOCAL_DECISION_ACTOR;
use workspace_runtime::pull_request_offline::OfflineSelection;
use workspace_runtime::space_presence::PlanPresence;
use workspace_runtime::space_programmes::{ProgrammeAuthor, SharedProgramme, is_shared_programme};

use gpui::Keystroke;

use super::flow_canvas::flow_card_height;
use super::flow_runs::MILLIS_PER_SECOND;
use super::multiplan_edit::named_group;
use super::multiplan_panel::{pr_questions, repository_notice};
use super::node_canvas::{MULTIPLAN_FIT_MAX_SCALE, PanZoom, Point2, Rect, Scene, hit_test};
use super::times::{epoch_seconds, relative_short};
use super::{
    CanvasPresence, MultiplanApprovalView, MultiplanLens, MultiplanPanelInput, MultiplanScene,
    PillView, PlanAction, PlanInput, PresenceMark, RepositoryPick, invalid, stack_label,
};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_LEFT, KEY_RIGHT, KEY_UP};
use crate::theme;

const MOTION: Duration = Duration::from_millis(theme::MULTIPLAN_MOTION_MS);
const PR_NUMBER_MARK: char = '#';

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
pub struct MultiplanQueueRow {
    pub id: String,
    pub key: String,
    pub title: String,
    pub repository: String,
    pub action: &'static str,
    pub decides: bool,
    search_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanQueueGroup {
    pub heading: String,
    pub rows: Vec<MultiplanQueueRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanQueue {
    pub groups: Vec<MultiplanQueueGroup>,
    pub matching: usize,
    pub total: usize,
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
    repository: RepositoryPick,
    stacks: Option<Vec<Stack>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiplanAction {
    Lens(MultiplanLens),
    Retry,
    EditTitle(String),
    Create,
    StackOpen,
    StackCancel,
    StackRepository(String),
    StackPick(String),
    Refresh,
    AskDelete,
    ConfirmDelete,
    CancelDelete,
    ToggleNearby(String),
    AddSelected,
    TakeOffline,
    ReleaseOffline,
    ToggleGoal,
    EditGoal(String),
    ApplyGoal,
    ShowPointer(bool),
    Popover(MultiplanPopover),
    DismissPopover,
    EditWindow(WindowField, String),
    WindowDay(i32),
    WindowEnabled,
    ApplyWindow,
    ToggleQueue,
    EditQueue(String),
    QueueFocus(String),
    ClearFocus,
    QueueDecide(String),
    QueueView(String),
    Plan(PlanAction),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanGraphNodeView {
    pub id: String,
    pub key: String,
    pub title: String,
    pub repository: String,
    pub facts: String,
    pub waits_on: Vec<(String, String)>,
    pub unblocks: Vec<(String, String)>,
    pub rank: Option<usize>,
    pub on_path: bool,
    pub on_provider: bool,
    running: bool,
    state: MultiplanStandingState,
    failure: Option<MultiplanFailure>,
    pub pill: PillView,
}

impl MultiplanGraphNodeView {
    pub fn done(&self) -> bool {
        matches!(self.state, MultiplanStandingState::Merged | MultiplanStandingState::Closed)
    }

    pub fn in_lens(&self, lens: &MultiplanLens) -> bool {
        match lens {
            MultiplanLens::All => true,
            MultiplanLens::Next => self.rank.is_some(),
            MultiplanLens::Running => self.running,
            MultiplanLens::Blocked => !self.waits_on.is_empty(),
            MultiplanLens::NeedsMe => matches!(
                self.state,
                MultiplanStandingState::NeedsAnswer | MultiplanStandingState::NeedsApproval
            ),
            MultiplanLens::Failing => self.failure.is_some(),
            MultiplanLens::CriticalPath => self.on_path,
            MultiplanLens::Repository(name) => self.repository == *name,
        }
    }

    fn moved_since(&self, before: &Self) -> bool {
        self.pill != before.pill || self.facts != before.facts || self.waits_on != before.waits_on
    }
}

type GraphCell = (usize, usize);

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
    Clear,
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
            KEY_ESCAPE => Some(Self::Clear),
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

#[derive(Debug, Clone, PartialEq)]
pub struct MultiplanGraphView {
    nodes: Vec<MultiplanGraphNodeView>,
    scene: MultiplanScene,
    opacity: Vec<f32>,
    pub path_line: Option<String>,
    pub cycle_line: Option<String>,
    pub cycle: Vec<[(String, String); 2]>,
}

#[derive(Debug, Clone)]
struct GraphMotion {
    from: MultiplanGraphView,
    started: Instant,
}

#[derive(Debug, Clone)]
struct PastRevision {
    revision: i64,
    view: MultiplanAnalysisView,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiplanAnalysisView {
    pub id: String,
    pub title: String,
    pub totals: String,
    pub graph: MultiplanGraphView,
    queue: Vec<MultiplanQueueGroup>,
    source: Rc<MultiplanAnalysis>,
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

fn needs_you_bucket(bucket: MultiplanBucket) -> bool {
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

fn failure_label(failure: Option<MultiplanFailure>) -> &'static str {
    match failure {
        Some(MultiplanFailure::CiRed) => copy::MULTIPLAN_CI_RED,
        Some(MultiplanFailure::Conflicting) => copy::MULTIPLAN_FAILURE_CONFLICTS,
        Some(MultiplanFailure::ChangesRequested) => copy::MULTIPLAN_FAILURE_CHANGES_REQUESTED,
        Some(MultiplanFailure::ChecksFailed) => copy::MULTIPLAN_FAILURE_CHECKS,
        Some(MultiplanFailure::NeedsFix) | None => copy::MULTIPLAN_STATUS_NEEDS_FIX,
    }
}

fn standing_pill(
    standing: &MultiplanStanding,
    pr: &MultiplanPr,
    window_start: Option<&str>,
    reported: bool,
) -> PillView {
    let (label, tone) = match standing.state {
        MultiplanStandingState::Merged => (copy::MULTIPLAN_STATUS_MERGED, BadgeTone::Success),
        MultiplanStandingState::Closed => (copy::MULTIPLAN_STATUS_CLOSED, BadgeTone::Neutral),
        MultiplanStandingState::Running => (copy::MULTIPLAN_STATUS_BUILDING, BadgeTone::Info),
        MultiplanStandingState::NeedsAnswer => {
            (copy::MULTIPLAN_STATUS_WAITS_YOU, BadgeTone::Accent)
        }
        MultiplanStandingState::Failing => (failure_label(standing.failure), BadgeTone::Danger),
        MultiplanStandingState::Blocked => (copy::MULTIPLAN_STATUS_BLOCKED, BadgeTone::Warning),
        MultiplanStandingState::Unavailable if reported => {
            (copy::MULTIPLAN_OUTCOME_PLANNED, BadgeTone::Neutral)
        }
        MultiplanStandingState::Unavailable => (
            match repository_notice(pr) {
                Some(notice) => return PillView::new(notice.pill.label, BadgeTone::Neutral),
                None => copy::MULTIPLAN_APPROVE_UNAVAILABLE,
            },
            BadgeTone::Neutral,
        ),
        MultiplanStandingState::NeedsApproval => {
            (copy::MULTIPLAN_STATUS_NEEDS_APPROVAL, BadgeTone::Accent)
        }
        MultiplanStandingState::ReadyToMerge => {
            (copy::MULTIPLAN_STATUS_READY_MERGE, BadgeTone::Success)
        }
        MultiplanStandingState::ReadyToBuild => {
            return PillView::new(copy::multiplan_queue_ready(window_start), BadgeTone::Teal);
        }
        MultiplanStandingState::Approved => (copy::MULTIPLAN_APPROVAL_APPROVED, BadgeTone::Teal),
    };
    PillView::new(label, tone)
}

fn ci_label(ci: MultiplanCiStatus) -> Option<&'static str> {
    match ci {
        MultiplanCiStatus::Green => Some(copy::MULTIPLAN_CI_GREEN),
        MultiplanCiStatus::Red => Some(copy::MULTIPLAN_CI_RED),
        MultiplanCiStatus::Running => Some(copy::MULTIPLAN_CI_RUNNING),
        MultiplanCiStatus::Flaky => Some(copy::MULTIPLAN_CI_FLAKY),
        MultiplanCiStatus::Unknown => None,
    }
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

fn missing_group_for(id: &str) -> Error {
    Error::Validation { reason: copy::multiplan_missing_group(id) }
}

pub(super) fn missing_pr_for(id: &str) -> Error {
    Error::Validation { reason: copy::multiplan_missing_pr(id) }
}

pub(super) fn find_pr<'a>(snapshot: &'a MultiplanSnapshot, id: &str) -> Result<&'a MultiplanPr> {
    snapshot.prs.iter().find(|pr| pr.id == id).ok_or_else(|| missing_pr_for(id))
}

pub(super) fn near_key(pr: &MultiplanPr, home: &MultiplanPr) -> String {
    let repository = repository_label(pr).name;
    let number =
        pr.key.strip_prefix(&repository).filter(|number| number.starts_with(PR_NUMBER_MARK));
    match number {
        Some(number) if pr.repository_id == home.repository_id => number.to_owned(),
        Some(number) => format!("{}{number}", pr.repository.name),
        None => pr.key.clone(),
    }
}

fn node_facts(
    snapshot: &MultiplanSnapshot,
    pr: &MultiplanPr,
    standing: &MultiplanStanding,
) -> String {
    let open = pr_questions(snapshot, pr)
        .filter(|question| question.state == MultiplanQuestionState::Open)
        .count();
    let labelled = standing.failure == Some(MultiplanFailure::CiRed)
        && standing.state == MultiplanStandingState::Failing;
    [
        named_group(snapshot, pr).map(|(_, label)| label.to_owned()),
        (open > 0).then(|| copy::multiplan_open_questions(open)),
        ci_label(pr.ci).filter(|_| !labelled).map(str::to_owned),
        pr.estimated_minutes.map(copy::multiplan_estimate),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(copy::MULTIPLAN_META_SEPARATOR)
}

fn node_view(
    analysis: &MultiplanAnalysis,
    standings: &[MultiplanStanding],
    shared: Option<&SharedProgramme>,
    id: &str,
) -> Result<MultiplanGraphNodeView> {
    let snapshot = &analysis.snapshot;
    let pr = find_pr(snapshot, id)?;
    let standing =
        standings.iter().find(|held| held.pr_id == id).ok_or_else(|| missing_pr_for(id))?;
    let link = |id: &String| Ok::<_, Error>((id.clone(), near_key(find_pr(snapshot, id)?, pr)));
    let window_start = snapshot.build_window.as_ref().map(|window| window.local_start.as_str());
    let critical = analysis.graph.critical_path.as_ref().filter(|path| path.minutes > 0);
    let reported = shared.is_some_and(|shared| shared.plans.contains_key(id));
    let running = match standing.state {
        MultiplanStandingState::Merged | MultiplanStandingState::Closed => false,
        MultiplanStandingState::Running => true,
        _ => pr.ci == MultiplanCiStatus::Running,
    };
    Ok(MultiplanGraphNodeView {
        id: pr.id.clone(),
        key: near_key(pr, pr),
        title: pr.title.clone(),
        repository: repository_label(pr).name,
        facts: node_facts(snapshot, pr, standing),
        waits_on: standing.waits_on.iter().map(link).collect::<Result<_>>()?,
        unblocks: standings
            .iter()
            .filter(|held| held.waits_on.iter().any(|blocker| blocker == id))
            .map(|held| link(&held.pr_id))
            .collect::<Result<_>>()?,
        rank: analysis
            .next
            .iter()
            .filter(|ranked| ranked.bucket != MultiplanBucket::Waiting)
            .position(|ranked| ranked.pr_id == id)
            .map(|position| position + 1),
        on_path: critical.is_some_and(|path| path.pr_ids.iter().any(|held| held == id)),
        on_provider: matches!(pr.source, MultiplanPrSource::Provider { .. }),
        running,
        state: standing.state,
        failure: standing.failure,
        pill: standing_pill(standing, pr, window_start, reported),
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
    let position = |id: &str| graph.nodes.iter().position(|pr| pr.id == id);
    let edges: Vec<(usize, usize)> = graph
        .blocking_edges
        .iter()
        .filter_map(|edge| position(&edge.from_pr_id).zip(position(&edge.to_pr_id)))
        .collect();
    team_docs::dependency_columns(graph.nodes.len(), &edges)
}

impl MultiplanGraphView {
    pub fn scene(&self) -> &Scene {
        &self.scene.scene
    }

    pub(super) fn plans(&self) -> impl Iterator<Item = (&str, &Rect)> {
        self.scene.cards.iter().map(|card| card.pr_id.as_str()).zip(&self.scene.scene.nodes)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &MultiplanGraphNodeView> {
        self.nodes.iter()
    }

    pub fn node_opacity(&self, slot: usize) -> Option<f32> {
        self.opacity.get(slot).copied()
    }

    pub fn chain_of(&self, id: &str) -> Option<BTreeSet<usize>> {
        let start = self.index_of(id)?;
        let edges = &self.scene.scene.edges;
        let reach = |forward: bool| {
            reached(start, |at| {
                edges.iter().filter(|edge| edge.directed).filter_map(move |edge| {
                    let (from, to) = (edge.from, edge.to);
                    let (here, there) = if forward { (from, to) } else { (to, from) };
                    (here == at).then_some(there)
                })
            })
        };
        Some(&reach(true) | &reach(false))
    }

    fn translated(&self, delta: Point2) -> Self {
        Self { scene: self.scene.translated(delta), ..self.clone() }
    }

    fn blended(&self, from: &Self, progress: f32) -> Self {
        let blend = self.scene.blend(&from.scene, progress);
        let departed = blend.departed.iter().filter_map(|slot| from.nodes.get(*slot).cloned());
        Self {
            nodes: self.nodes.iter().cloned().chain(departed).collect(),
            scene: blend.scene,
            opacity: blend.opacity,
            path_line: self.path_line.clone(),
            cycle_line: self.cycle_line.clone(),
            cycle: self.cycle.clone(),
        }
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|node| node.id == id)
    }

    fn rect_of(&self, id: &str) -> Option<Rect> {
        self.scene.scene.nodes.get(self.index_of(id)?).copied()
    }

    pub fn node(&self, id: &str) -> Option<&MultiplanGraphNodeView> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn members(&self, lens: &MultiplanLens) -> BTreeSet<usize> {
        let admitted = self.nodes.iter().enumerate().filter(|(_, node)| node.in_lens(lens));
        admitted.map(|(slot, _)| slot).collect()
    }

    fn extent(&self, lens: &MultiplanLens) -> Option<Rect> {
        self.members(lens)
            .iter()
            .filter_map(|slot| self.scene.scene.nodes.get(*slot).copied())
            .reduce(|left, right| left.union(&right))
    }

    fn start(&self) -> Option<String> {
        let first = self.nodes.iter().min_by_key(|node| (node.rank.is_none(), node.rank))?;
        Some(first.id.clone())
    }

    fn moved_since(&self, before: &Self) -> BTreeSet<String> {
        self.nodes
            .iter()
            .filter(|node| before.node(&node.id).is_none_or(|held| node.moved_since(held)))
            .map(|node| node.id.clone())
            .collect()
    }

    fn contains(&self, id: &str) -> bool {
        self.index_of(id).is_some()
    }

    fn id_at(&self, index: usize) -> Option<String> {
        self.nodes.get(index).map(|node| node.id.clone())
    }

    fn step_of(&self, index: usize) -> Option<usize> {
        self.scene.cards.get(index).map(|card| card.step)
    }

    fn step(&self, from: &str, movement: GraphMove) -> Option<String> {
        let index = self.index_of(from)?;
        let target = match movement {
            GraphMove::Left | GraphMove::Right => self.neighbour(index, movement)?,
            GraphMove::Up => index.checked_sub(1)?,
            GraphMove::Down => index + 1,
        };
        let same_column = self.step_of(target) == self.step_of(index);
        (matches!(movement, GraphMove::Left | GraphMove::Right) || same_column)
            .then(|| self.id_at(target))
            .flatten()
    }

    fn neighbour(&self, index: usize, movement: GraphMove) -> Option<usize> {
        let rightward = movement == GraphMove::Right;
        let here = self.step_of(index)?;
        self.scene
            .scene
            .edges
            .iter()
            .enumerate()
            .filter(|(edge, link)| link.directed && self.scene.scene.route(*edge).is_some())
            .filter_map(|(_, link)| match rightward {
                true => (link.from == index).then_some(link.to),
                false => (link.to == index).then_some(link.from),
            })
            .filter_map(|target| Some((target, self.step_of(target)?)))
            .min_by_key(|(target, step)| {
                let ahead = if rightward { *step >= here } else { *step <= here };
                (!ahead, step.abs_diff(here) + target.abs_diff(index))
            })
            .map(|(target, _)| target)
    }

    fn build(analysis: &MultiplanAnalysis, shared: Option<&SharedProgramme>) -> Result<Self> {
        let graph = &analysis.graph;
        let critical = graph.critical_path.as_ref().filter(|path| path.minutes > 0);
        let key_of = |id: &str| {
            graph
                .nodes
                .iter()
                .find(|pr| pr.id == id)
                .map(|pr| pr.key.clone())
                .ok_or_else(|| missing_pr_for(id))
        };
        let standings = standings(analysis, shared)?;
        let scene = MultiplanScene::build(analysis, &standings);
        let nodes = scene
            .cards
            .iter()
            .map(|card| node_view(analysis, &standings, shared, &card.pr_id))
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
        let cycle = graph
            .blocking_cycle
            .iter()
            .flat_map(|cycle| &cycle.edge_ids)
            .map(|id| {
                let edge = graph
                    .blocking_edges
                    .iter()
                    .find(|edge| &edge.id == id)
                    .ok_or_else(|| missing_edge(id))?;
                let end = |pr: &String| Ok::<_, Error>((pr.clone(), key_of(pr)?));
                Ok([end(&edge.from_pr_id)?, end(&edge.to_pr_id)?])
            })
            .collect::<Result<Vec<_>>>()?;
        let cycle_line = graph.blocking_cycle.is_some().then(|| {
            let edges: Vec<_> = cycle
                .iter()
                .map(|[from, to]| format!("{}{}{}", from.1, copy::SPACED_ARROW, to.1))
                .collect();
            copy::multiplan_cycle(&edges.join(", "))
        });
        let opacity = vec![1.0; nodes.len()];
        Ok(Self { nodes, scene, opacity, path_line, cycle_line, cycle })
    }
}

fn queue_groups(analysis: &MultiplanAnalysis) -> Result<Vec<MultiplanQueueGroup>> {
    let snapshot = &analysis.snapshot;
    let window_start = snapshot.build_window.as_ref().map(|window| window.local_start.as_str());
    analysis
        .board
        .iter()
        .map(|group| {
            let (heading, action, decides) = match group.bucket {
                MultiplanBucket::NeedsAnswer => {
                    (copy::MULTIPLAN_QUEUE_ANSWER.to_owned(), copy::MULTIPLAN_ANSWER_ACTION, true)
                }
                MultiplanBucket::NeedsApproval => (
                    copy::MULTIPLAN_QUEUE_APPROVE.to_owned(),
                    copy::MULTIPLAN_QUEUE_APPROVE_ACTION,
                    true,
                ),
                MultiplanBucket::ReadyToBuild => (
                    copy::multiplan_queue_ready(window_start),
                    copy::MULTIPLAN_QUEUE_VIEW_ACTION,
                    false,
                ),
                MultiplanBucket::Waiting => (
                    copy::MULTIPLAN_QUEUE_WAITING.to_owned(),
                    copy::MULTIPLAN_QUEUE_VIEW_ACTION,
                    false,
                ),
                MultiplanBucket::InProgress => (
                    copy::MULTIPLAN_QUEUE_RUNNING.to_owned(),
                    copy::MULTIPLAN_QUEUE_VIEW_ACTION,
                    false,
                ),
            };
            let rows = group
                .pr_ids
                .iter()
                .map(|id| {
                    let pr = find_pr(snapshot, id)?;
                    let repository = repository_label(pr).name;
                    let section = snapshot
                        .groups
                        .iter()
                        .find(|section| section.id == pr.group_id)
                        .ok_or_else(|| missing_group_for(&pr.group_id))?;
                    let search_text =
                        format!("{} {} {repository} {}", pr.key, pr.title, section.label)
                            .to_lowercase();
                    Ok(MultiplanQueueRow {
                        id: pr.id.clone(),
                        key: pr.key.clone(),
                        title: pr.title.clone(),
                        repository,
                        action,
                        decides,
                        search_text,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(MultiplanQueueGroup { heading, rows })
        })
        .collect()
}

impl MultiplanAnalysisView {
    pub fn queue(&self, query: &str) -> MultiplanQueue {
        let needle = query.trim().to_lowercase();
        let groups: Vec<MultiplanQueueGroup> = self
            .queue
            .iter()
            .map(|group| MultiplanQueueGroup {
                heading: group.heading.clone(),
                rows: group
                    .rows
                    .iter()
                    .filter(|row| row.search_text.contains(&needle))
                    .cloned()
                    .collect(),
            })
            .filter(|group| !group.rows.is_empty())
            .collect();
        MultiplanQueue {
            matching: groups.iter().map(|group| group.rows.len()).sum(),
            total: self.queue.iter().map(|group| group.rows.len()).sum(),
            groups,
        }
    }

    pub fn build(analysis: &MultiplanAnalysis, shared: Option<&SharedProgramme>) -> Result<Self> {
        let snapshot = &analysis.snapshot;
        Ok(Self {
            id: snapshot.multiplan.id.clone(),
            title: snapshot.multiplan.title.clone(),
            graph: MultiplanGraphView::build(analysis, shared)?,
            queue: queue_groups(analysis)?,
            totals: copy::multiplan_totals(
                snapshot.prs.len(),
                snapshot.multiplan.repository_ids.len(),
                approved_count(snapshot),
            ),
            source: Rc::new(analysis.clone()),
        })
    }
}

pub struct ShownAnalysis {
    pub own: MultiplanAnalysis,
    pub merged: Option<MultiplanAnalysis>,
}

impl From<MultiplanAnalysis> for ShownAnalysis {
    fn from(own: MultiplanAnalysis) -> Self {
        Self { own, merged: None }
    }
}

#[derive(Debug, Clone)]
pub struct MultiplanTab {
    pub selected: bool,
    pub load: MultiplanLoad,
    pub summary_load: MultiplanLoad,
    pub summary_retries: usize,
    summaries: BTreeMap<String, ProgrammeSummary>,
    pub lens: MultiplanLens,
    multiplans: Vec<Multiplan>,
    shared: Vec<Arc<SharedProgramme>>,
    current: Option<String>,
    analysis: Option<MultiplanAnalysisView>,
    pub(super) snapshot: Option<MultiplanSnapshot>,
    pub(super) approval_pr: Option<String>,
    derived_target: Option<(String, String)>,
    confirmed: bool,
    open_pr_armed: bool,
    pub(super) busy: bool,
    composing: bool,
    creating: Rc<Cell<bool>>,
    approval: Option<MultiplanApprovalView>,
    pub(super) panel: MultiplanPanelInput,
    pub(super) nearby: Vec<MultiplanPr>,
    pub plan: PlanInput,
    pub(crate) nearby_loaded: bool,
    nearby_selected: BTreeSet<String>,
    nearby_query: String,
    pub(crate) popover: Option<MultiplanPopover>,
    pub(crate) goal_editing: bool,
    reported_cycle: Option<String>,
    window: WindowDraft,
    goal: String,
    stack_pick: StackPick,
    pub(crate) title: String,
    graph_focus: Option<String>,
    changed: BTreeSet<String>,
    queue_collapsed: bool,
    queue_query: String,
    deleting: bool,
    history: Vec<i64>,
    past: Option<PastRevision>,
    wanted: Option<i64>,
    motion: Option<GraphMotion>,
    pub canvas: PanZoom,
    pub presence: CanvasPresence,
}

impl Default for MultiplanTab {
    fn default() -> Self {
        Self {
            selected: false,
            load: MultiplanLoad::Idle,
            summary_load: MultiplanLoad::Idle,
            summary_retries: 0,
            summaries: BTreeMap::new(),
            lens: MultiplanLens::All,
            multiplans: Vec::new(),
            shared: Vec::new(),
            current: None,
            analysis: None,
            snapshot: None,
            approval_pr: None,
            derived_target: None,
            confirmed: false,
            open_pr_armed: false,
            busy: false,
            composing: false,
            creating: Rc::default(),
            approval: None,
            panel: MultiplanPanelInput::default(),
            nearby: Vec::new(),
            plan: PlanInput::default(),
            nearby_loaded: false,
            nearby_selected: BTreeSet::new(),
            nearby_query: String::new(),
            popover: None,
            goal_editing: false,
            reported_cycle: None,
            window: WindowDraft::of(None),
            goal: String::new(),
            stack_pick: StackPick::default(),
            title: String::new(),
            graph_focus: None,
            changed: BTreeSet::new(),
            queue_collapsed: false,
            queue_query: String::new(),
            deleting: false,
            history: Vec::new(),
            past: None,
            wanted: None,
            motion: None,
            canvas: PanZoom::with_fit_max(MULTIPLAN_FIT_MAX_SCALE),
            presence: CanvasPresence::default(),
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
        self.shown()
    }

    fn shown(&self) -> Option<&MultiplanAnalysisView> {
        shown_view(&self.past, &self.analysis)
    }

    pub fn take_new_cycle(&mut self) -> Option<String> {
        let current = self.analysis.as_ref().and_then(|view| view.graph.cycle_line.clone());
        if current == self.reported_cycle {
            return None;
        }
        self.reported_cycle.clone_from(&current);
        current
    }

    pub fn read_only(&self) -> bool {
        self.past.is_some() || self.is_shared()
    }

    pub fn is_shared(&self) -> bool {
        self.current().is_some_and(is_shared_programme)
    }

    pub fn held_programme(&self) -> Option<&str> {
        self.current().filter(|id| !is_shared_programme(id))
    }

    fn shared(&self, id: &str) -> Option<&Arc<SharedProgramme>> {
        self.shared.iter().find(|shared| shared.id() == id)
    }

    pub fn current_shared(&self) -> Option<Arc<SharedProgramme>> {
        self.current().and_then(|id| self.shared(id)).cloned()
    }

    pub fn set_shared(&mut self, shared: Vec<Arc<SharedProgramme>>) -> bool {
        if self.shared == shared {
            return false;
        }
        self.shared = shared;
        let mut held = std::mem::take(&mut self.multiplans);
        held.retain(|multiplan| !is_shared_programme(&multiplan.id));
        self.multiplans = self.with_shared(held);
        true
    }

    pub fn shared_line(&self) -> Option<String> {
        let shared =
            self.current().filter(|id| is_shared_programme(id)).and_then(|id| self.shared(id))?;
        let goal = shared.snapshot.multiplan.goal.as_deref();
        Some(copy::programme_reported_by(&author_names(&shared.authors), goal))
    }

    pub fn is_reported(&self, id: &str) -> bool {
        self.current()
            .and_then(|current| self.shared(current))
            .is_some_and(|shared| shared.plans.contains_key(id))
    }

    pub fn plan_report(&self, id: &str) -> Option<String> {
        let shared = self.current().and_then(|current| self.shared(current))?;
        let plan = shared.plans.get(id)?;
        let now = epoch_seconds(SystemTime::now());
        let facts = plan.facts.as_ref().map(|facts| {
            (
                author_name(&facts.reporter),
                relative_short(facts.reported_at_ms / MILLIS_PER_SECOND, now),
            )
        });
        let facts = facts.as_ref().map(|(reporter, ago)| (reporter.as_str(), ago.as_str()));
        Some(copy::programme_plan_report(&author_name(&plan.author), facts))
    }

    fn with_shared(&self, mut multiplans: Vec<Multiplan>) -> Vec<Multiplan> {
        let shared = self.shared.iter().filter(|shared| is_shared_programme(shared.id()));
        let shared = shared.map(|shared| &shared.snapshot.multiplan);
        multiplans.extend(shared.cloned());
        multiplans
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn revision_index(&self) -> Option<usize> {
        let shown = self.past.as_ref().map(|past| past.revision);
        let head = self.history.len().checked_sub(1)?;
        match shown {
            Some(revision) => self.history.iter().position(|held| *held == revision),
            None => Some(head),
        }
    }

    pub fn revision_at(&self, index: usize) -> Option<i64> {
        self.history.get(index).copied()
    }

    pub fn is_head_index(&self, index: usize) -> bool {
        index + 1 == self.history.len()
    }

    pub fn revision_line(&self) -> Option<String> {
        let index = self.revision_index()?;
        Some(copy::multiplan_revision_position(
            self.revision_at(index)?,
            index + 1,
            self.history.len(),
        ))
    }

    pub fn set_history(&mut self, mut revisions: Vec<i64>) {
        revisions.sort_unstable();
        self.history = revisions;
        let kept = self.past.as_ref().is_none_or(|past| self.history.contains(&past.revision));
        if !kept {
            self.show_head();
        }
    }

    pub fn request_revision(&mut self, index: usize) -> Option<i64> {
        if self.is_head_index(index) {
            self.wanted = None;
            self.show_head();
            return None;
        }
        let revision = self.revision_at(index)?;
        self.wanted = Some(revision);
        Some(revision)
    }

    pub fn show_past(&mut self, analysis: &MultiplanAnalysis) -> Result<()> {
        if self.wanted != Some(analysis.snapshot.multiplan.revision) {
            return Ok(());
        }
        let view = MultiplanAnalysisView::build(analysis, None)?;
        if self.current.as_deref() != Some(view.id.as_str()) {
            return Err(invalid(copy::MULTIPLAN_LOAD_FAILED));
        }
        let before = self.shown().map(|shown| shown.graph.clone());
        self.past = Some(PastRevision { revision: analysis.snapshot.multiplan.revision, view });
        self.approval_pr = None;
        self.begin_motion(before);
        self.revalidate_graph_focus();
        Ok(())
    }

    pub fn show_head(&mut self) {
        if self.past.is_none() {
            return;
        }
        let before = self.shown().map(|shown| shown.graph.clone());
        self.past = None;
        self.begin_motion(before);
        self.revalidate_graph_focus();
    }

    fn begin_motion(&mut self, before: Option<MultiplanGraphView>) {
        self.motion = None;
        let (Some(before), Some(after)) = (before, self.shown().map(|shown| shown.graph.clone()))
        else {
            return;
        };
        let viewport = *self.canvas.viewport();
        let centre = (viewport.size.0 * 0.5, viewport.size.1 * 0.5);
        let world = viewport.to_world(centre);
        let from = match before.scene.carried_anchor(&after.scene, world) {
            Some((old, new)) => {
                self.canvas.hold(centre, new);
                before.translated((new.0 - old.0, new.1 - old.1))
            }
            None => before,
        };
        self.motion = Some(GraphMotion { from, started: Instant::now() });
    }

    pub fn animating(&self) -> bool {
        self.motion.as_ref().is_some_and(|motion| motion.started.elapsed() < MOTION)
    }

    pub fn motion_frame(&self) -> Option<MultiplanGraphView> {
        let graph = &self.shown()?.graph;
        let motion = self.motion.as_ref().filter(|_| self.animating())?;
        let progress = motion.started.elapsed().as_secs_f32() / MOTION.as_secs_f32();
        Some(graph.blended(&motion.from, progress.clamp(0.0, 1.0)))
    }

    pub fn approval(&self) -> Option<&MultiplanApprovalView> {
        self.approval.as_ref()
    }

    pub fn graph_focus(&self) -> Option<&str> {
        self.graph_focus.as_deref()
    }

    fn revalidate_graph_focus(&mut self) {
        let kept = self.graph_focus.take();
        let Some(view) = shown_view(&self.past, &self.analysis) else {
            return;
        };
        self.graph_focus = kept.filter(|id| view.graph.contains(id));
        if view.graph.members(&self.lens).is_empty()
            && matches!(self.lens, MultiplanLens::Repository(_))
        {
            self.lens = MultiplanLens::All;
        }
    }

    pub fn lit(&self, graph: &MultiplanGraphView) -> Option<BTreeSet<usize>> {
        match (self.graph_focus(), &self.lens) {
            (Some(id), _) => graph.chain_of(id),
            (None, MultiplanLens::All) => None,
            (None, lens) => Some(graph.members(lens)),
        }
    }

    pub fn is_changed(&self, id: &str) -> bool {
        self.past.is_none() && self.changed.contains(id)
    }

    pub fn can_open(&self, id: &str) -> bool {
        !self.read_only() && !self.is_reported(id)
    }

    pub fn revision(&self) -> Option<i64> {
        self.snapshot.as_ref().map(|snapshot| snapshot.multiplan.revision)
    }

    pub fn clear_focus(&mut self) -> bool {
        if self.graph_focus.take().is_some() {
            return true;
        }
        std::mem::replace(&mut self.lens, MultiplanLens::All) != MultiplanLens::All
    }

    fn set_focus(&mut self, id: String) {
        self.changed.remove(&id);
        self.graph_focus = Some(id);
    }

    fn land_graph_focus(&mut self, next: Option<String>) {
        let Some(next) = next else {
            return;
        };
        if let Some(rect) = self.shown().and_then(|view| view.graph.rect_of(&next)) {
            self.canvas.reveal(rect);
        }
        self.graph_focus = Some(next);
    }

    pub fn move_graph_focus(&mut self, movement: GraphMove) {
        let Some(view) = self.shown() else {
            return;
        };
        let next = match self.graph_focus() {
            Some(from) => view.graph.step(from, movement),
            None => view.graph.start(),
        };
        let Some(next) = next else {
            return;
        };
        if let Some(rect) = view.graph.rect_of(&next) {
            self.canvas.reveal(rect);
        }
        self.set_focus(next);
    }

    pub fn queue_collapsed(&self) -> bool {
        self.queue_collapsed
    }

    pub fn point_at(&mut self, at: Option<Point2>) {
        let world = at.map(|at| self.canvas.viewport().to_world(at));
        let graph = shown_view(&self.past, &self.analysis).map(|view| &view.graph);
        self.presence.point_at(graph, world);
    }

    pub fn presence_marks(&self) -> Option<Vec<PresenceMark>> {
        let drawn = self.selected && self.load == MultiplanLoad::Loaded;
        let graph = &self.shown().filter(|_| drawn)?.graph;
        graph.plans().next()?;
        Some(match self.motion_frame() {
            Some(frame) => self.presence.marks(&frame),
            None => self.presence.marks(graph),
        })
    }

    pub fn approval_plan(&self) -> Option<&str> {
        self.approval_pr.as_deref()
    }

    pub fn own_presence(&self) -> PlanPresence {
        self.presence.own(self.graph_focus())
    }

    pub fn deleting(&self) -> bool {
        self.deleting
    }

    pub fn set_deleting(&mut self, deleting: bool) {
        self.deleting = deleting;
    }

    pub fn toggle_queue(&mut self) {
        self.queue_collapsed = !self.queue_collapsed;
    }

    pub fn queue_query(&self) -> &str {
        &self.queue_query
    }

    pub fn set_queue_query(&mut self, query: String) {
        self.queue_query = query;
    }

    pub fn focus_graph(&mut self, id: &str) -> Result<()> {
        let rect = self
            .shown()
            .and_then(|view| view.graph.rect_of(id))
            .ok_or_else(|| missing_pr_for(id))?;
        self.canvas.reveal(rect);
        self.set_focus(id.to_owned());
        Ok(())
    }

    pub fn shown_lens(&self) -> &MultiplanLens {
        self.past.as_ref().map_or(&self.lens, |past| &past.lens)
    }

    pub fn set_lens(&mut self, lens: MultiplanLens) {
        self.graph_focus = None;
        self.lens = lens;
        if let Some(extent) = self.shown().and_then(|view| view.graph.extent(&self.lens)) {
            self.canvas.frame(extent);
        }
    }

    pub fn review_identity(&self, id: &str) -> Result<Option<ProviderPrIdentity>> {
        Ok(match &find_pr(self.loaded_snapshot()?, id)?.source {
            MultiplanPrSource::Provider { identity } => Some(identity.clone()),
            MultiplanPrSource::Local { .. } => None,
        })
    }

    pub fn end_graph_drag(&mut self) -> Option<String> {
        let click = self.canvas.end_drag()?;
        let graph = &self.shown()?.graph;
        let world = self.canvas.viewport().to_world(click);
        let hit = hit_test(&graph.scene().nodes, world).and_then(|slot| graph.id_at(slot));
        let opens = self.graph_focus() == hit.as_deref();
        match &hit {
            Some(id) => self.set_focus(id.clone()),
            None => self.graph_focus = None,
        }
        hit.filter(|_| opens)
    }

    pub fn settle_graph(&mut self, size: Point2) {
        if let Some(view) = shown_view(&self.past, &self.analysis) {
            self.canvas.settle(&view.id, size, view.graph.scene().bounds);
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

    pub fn repositories(&self) -> Vec<MultiplanRepositoryLabel> {
        distinct_repositories(self.snapshot.as_ref())
    }

    pub fn shown_repositories(&self) -> Vec<MultiplanRepositoryLabel> {
        distinct_repositories(
            shown_view(&self.past, &self.analysis).map(|view| &view.source.snapshot),
        )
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

    pub fn open_stack_pick(&mut self, paths: Vec<String>) {
        let repository = RepositoryPick { paths, chosen: None };
        self.stack_pick = StackPick { open: true, repository, stacks: None };
    }

    pub fn close_stack_pick(&mut self) {
        self.stack_pick = StackPick::default();
    }

    pub fn stack_repository(&self) -> &RepositoryPick {
        &self.stack_pick.repository
    }

    pub fn choose_stack_repository(&mut self, path: &str) -> Result<()> {
        if !self.stack_pick.repository.paths.iter().any(|known| known == path) {
            return Err(invalid(copy::MULTIPLAN_STACKS_FAILED));
        }
        self.stack_pick.repository.chosen = Some(path.to_owned());
        self.stack_pick.stacks = None;
        Ok(())
    }

    pub fn set_stack_choices(&mut self, path: &str, stacks: Vec<Stack>) {
        if self.stack_pick.repository.chosen.as_deref() == Some(path) {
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
            .chosen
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
        self.prune_nearby();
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
        let visible: BTreeSet<String> = self.nearby().iter().map(|(pr, _)| pr.id.clone()).collect();
        self.nearby_selected.retain(|id| visible.contains(id));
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

    pub fn offline_selections(&self) -> Result<Vec<OfflineSelection>> {
        let selections: Vec<OfflineSelection> = self
            .loaded_snapshot()?
            .prs
            .iter()
            .filter_map(|pr| match &pr.source {
                MultiplanPrSource::Provider { identity } => Some(identity.clone().into()),
                MultiplanPrSource::Local { .. } => None,
            })
            .collect();
        if selections.is_empty() {
            return Err(invalid(copy::MULTIPLAN_NO_PROVIDER_PRS));
        }
        Ok(selections)
    }

    pub fn has_provider_prs(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.prs.iter().any(|pr| matches!(pr.source, MultiplanPrSource::Provider { .. }))
        })
    }

    pub fn has_active_builds(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.prs.iter().any(|pr| pr.status == MultiplanPrStatus::InProgress)
        })
    }

    pub fn window(&self) -> Option<&MultiplanBuildWindow> {
        self.snapshot.as_ref().and_then(|snapshot| snapshot.build_window.as_ref())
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
            self.set_focus(id.to_owned());
        }
        self.show_approval_pr(Some(id.to_owned()))
    }

    pub fn close_approval_pr(&mut self) -> Result<()> {
        self.show_approval_pr(None)
    }

    fn show_approval_pr(&mut self, id: Option<String>) -> Result<()> {
        self.approval_pr = id;
        self.derived_target = None;
        self.confirmed = false;
        self.open_pr_armed = false;
        self.reset_panel();
        self.rebuild_approval()
    }

    pub fn provider_target_query(&self) -> Option<(String, String)> {
        let snapshot = self.snapshot.as_ref()?;
        let pr = snapshot.prs.iter().find(|pr| Some(&pr.id) == self.approval_pr.as_ref())?;
        matches!(pr.source, MultiplanPrSource::Provider { .. })
            .then(|| (snapshot.multiplan.id.clone(), pr.key.clone()))
    }

    pub fn apply_target(&mut self, pr_key: String, branch: String) -> Result<()> {
        if !self.provider_target_query().is_some_and(|(_, current)| current == pr_key) {
            return Ok(());
        }
        self.derived_target = Some((pr_key, branch));
        self.rebuild_approval()
    }

    pub fn neighbours(&self) -> Option<[(String, bool); 2]> {
        let ids: Vec<&String> = self
            .shown()
            .into_iter()
            .flat_map(|view| view.graph.nodes())
            .map(|node| &node.id)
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
                    self.derived_target.as_ref(),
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
                    title: match self.shared(&multiplan.id) {
                        Some(shared) if is_shared_programme(shared.id()) => {
                            copy::programme_shared_title(
                                &multiplan.title,
                                &author_names(&shared.authors),
                            )
                        }
                        _ => multiplan.title.clone(),
                    },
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
            self.multiplans = self.with_shared(multiplans);
        }
        self.summary_load = MultiplanLoad::Loaded;
    }

    pub fn set_list(&mut self, multiplans: Vec<Multiplan>) {
        let multiplans = self.with_shared(multiplans);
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
        self.lens = MultiplanLens::All;
        self.analysis = None;
        self.history.clear();
        self.past = None;
        self.wanted = None;
        self.motion = None;
        self.graph_focus = None;
        self.changed.clear();
        self.deleting = false;
        self.snapshot = None;
        self.approval = None;
        self.approval_pr = None;
        self.confirmed = false;
        self.open_pr_armed = false;
        self.nearby.clear();
        self.plan = PlanInput::default();
        self.nearby_selected.clear();
        self.nearby_loaded = false;
        self.goal_editing = false;
        self.popover = None;
        self.reset_panel();
    }

    pub fn set_analysis(
        &mut self,
        ShownAnalysis { own: analysis, merged }: &ShownAnalysis,
    ) -> Result<()> {
        let shown = match merged {
            Some(merged) => merged,
            None => analysis,
        };
        let held = self.analysis.as_ref().filter(|_| self.load == MultiplanLoad::Loaded);
        if held.is_some_and(|held| *held.source == *shown)
            && self.snapshot.as_ref() == Some(&analysis.snapshot)
        {
            return Ok(());
        }
        let mut view = MultiplanAnalysisView::build(shown, self.current_shared().as_deref())?;
        view.queue = queue_groups(analysis)?;
        if self.current.as_deref() != Some(view.id.as_str()) {
            return Err(invalid(copy::MULTIPLAN_LOAD_FAILED));
        }
        let incoming = analysis.snapshot.multiplan.revision;
        if self.snapshot.as_ref().is_some_and(|held| held.multiplan.revision > incoming) {
            return Ok(());
        }
        if !self.is_shared() {
            self.summaries.insert(view.id.clone(), ProgrammeSummary::of(analysis));
        }
        if let Some(held) = &self.analysis {
            self.changed.extend(view.graph.moved_since(&held.graph));
        }
        if let Some(edited) = &self.approval_pr {
            self.changed.remove(edited);
        }
        let before = self
            .past
            .is_none()
            .then(|| self.analysis.as_ref().map(|held| held.graph.clone()))
            .flatten();
        let moved = self.snapshot.as_ref().is_some_and(|held| held.multiplan.revision != incoming);
        self.analysis = Some(view);
        if moved {
            self.begin_motion(before);
        }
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

pub(super) fn author_name(author: &ProgrammeAuthor) -> String {
    copy::programme_author(author.label.as_deref(), &author.device_id)
}

fn author_names(authors: &[ProgrammeAuthor]) -> Vec<String> {
    authors.iter().map(author_name).collect()
}

fn distinct_repositories(snapshot: Option<&MultiplanSnapshot>) -> Vec<MultiplanRepositoryLabel> {
    let mut labels: Vec<MultiplanRepositoryLabel> = Vec::new();
    for label in snapshot.iter().flat_map(|snapshot| &snapshot.prs).map(repository_label) {
        if !labels.iter().any(|known| known.name == label.name) {
            labels.push(label);
        }
    }
    labels
}

fn shown_view<'a>(
    past: &'a Option<PastRevision>,
    analysis: &'a Option<MultiplanAnalysisView>,
) -> Option<&'a MultiplanAnalysisView> {
    past.as_ref().map(|past| &past.view).or(analysis.as_ref())
}
