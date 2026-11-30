use std::ffi::OsStr;
use std::path::Path;

use shared_types::flow::FlowExecution;
use shared_types::{AgentRun, AgentRunId, AgentWorktreeOwnershipSnapshot, RunState};

use super::agent_runs::{run_kind_label, run_state_label, run_state_tone, run_title};
use super::edge_router::route_edges;
use super::flow_canvas::flow_card_height;
use super::flow_runs::{execution_state_label, execution_tone};
use super::node_canvas::{
    AGENT_MAP_FIT_MAX_SCALE, PanZoom, Point2, Rect, Scene, SceneEdge, SceneFrame, hit_test,
};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;
use crate::theme;

const ROOT: usize = 0;
const MAP_CANVAS_ID: &str = "agent-map";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MapGroup {
    Running,
    Review,
    Queued,
}

impl MapGroup {
    const EVERY: [Self; 3] = [Self::Running, Self::Review, Self::Queued];

    fn of(state: RunState) -> Self {
        match state {
            RunState::Preparing | RunState::Running | RunState::Pausing => Self::Running,
            RunState::Queued | RunState::Idle => Self::Queued,
            RunState::WaitingForAccount
            | RunState::Paused
            | RunState::Cancelling
            | RunState::Completed
            | RunState::Failed
            | RunState::Cancelled
            | RunState::RecoveryBlocked => Self::Review,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Running => copy::AGENT_MAP_GROUP_RUNNING,
            Self::Review => copy::AGENT_MAP_GROUP_REVIEW,
            Self::Queued => copy::AGENT_MAP_GROUP_QUEUED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapTarget {
    Orchestrator,
    Flow(String),
    Run(AgentRunId),
    Worktree,
}

#[derive(Debug, Clone)]
pub struct MapNode {
    pub target: MapTarget,
    pub kind: &'static str,
    pub label: String,
    pub meta: String,
    pub state: Option<(BadgeTone, &'static str)>,
    pub lit: bool,
}

#[derive(Debug, Clone)]
pub struct AgentMap {
    pub nodes: Vec<MapNode>,
    pub scene: Scene,
}

#[derive(Debug, Clone)]
struct OwnedWorktree {
    run_id: AgentRunId,
    label: String,
    path: String,
}

#[derive(Debug, Clone)]
pub struct AgentMapSession {
    pub canvas: PanZoom,
    flows: Vec<FlowExecution>,
    owned: Vec<OwnedWorktree>,
}

impl Default for AgentMapSession {
    fn default() -> Self {
        Self {
            canvas: PanZoom::with_fit_max(AGENT_MAP_FIT_MAX_SCALE),
            flows: Vec::new(),
            owned: Vec::new(),
        }
    }
}

struct Column {
    rank: usize,
    title: &'static str,
    nodes: std::ops::Range<usize>,
}

fn run_meta(run: &AgentRun) -> String {
    let state = (!matches!(run.state, RunState::Failed | RunState::RecoveryBlocked))
        .then(|| run_state_label(run.state).to_owned());
    run.provider
        .iter()
        .chain(run.ticket_ref.iter())
        .map(|text| escape_control(text))
        .chain(state)
        .collect::<Vec<_>>()
        .join(copy::AGENT_RUNS_SEPARATOR)
}

fn worktree_label(branch: Option<&String>, path: &str) -> String {
    let leaf = Path::new(path).file_name().and_then(OsStr::to_str);
    match branch.map(String::as_str).or(leaf) {
        Some(name) => escape_control(name),
        None => escape_control(path),
    }
}

fn flow_covers(execution: &FlowExecution, run: &AgentRun) -> bool {
    let id = run.run_id.to_hex();
    execution.nodes.iter().any(|node| node.agent_run_ids.contains(&id))
}

fn card_height() -> f32 {
    flow_card_height(true, theme::AGENT_MAP_LABEL_LINES)
}

fn layout(columns: &[Column], count: usize) -> (Vec<Rect>, Vec<SceneFrame>) {
    let mut rects = vec![Rect::new(0.0, 0.0, 0.0, 0.0); count];
    let mut frames = Vec::new();
    let mut tops = std::collections::BTreeMap::new();
    for column in columns {
        let x = column.rank as f32
            * (theme::AGENT_MAP_COLUMN_WIDTH_PX + theme::AGENT_MAP_COLUMN_GAP_PX);
        let top = tops.entry(column.rank).or_insert(0.0_f32);
        let height = theme::AGENT_MAP_FRAME_HEADER_PX
            + column.nodes.len() as f32 * (card_height() + theme::AGENT_MAP_NODE_GAP_PX);
        for (offset, index) in column.nodes.clone().enumerate() {
            rects[index] = Rect::new(
                x,
                *top + theme::AGENT_MAP_FRAME_HEADER_PX
                    + offset as f32 * (card_height() + theme::AGENT_MAP_NODE_GAP_PX),
                theme::AGENT_MAP_COLUMN_WIDTH_PX,
                card_height(),
            );
        }
        frames.push(SceneFrame {
            rect: Rect::new(x, *top, theme::AGENT_MAP_COLUMN_WIDTH_PX, height),
            title: column.title.to_owned(),
        });
        *top += height + theme::AGENT_MAP_FRAME_GAP_PX;
    }
    (rects, frames)
}

impl AgentMapSession {
    pub fn apply(&mut self, flows: Vec<FlowExecution>, ownership: AgentWorktreeOwnershipSnapshot) {
        self.flows = flows;
        self.owned = match ownership {
            AgentWorktreeOwnershipSnapshot::Available { rows } => rows
                .into_iter()
                .filter_map(|row| {
                    row.owner.map(|owner| OwnedWorktree {
                        run_id: owner.run_id,
                        label: worktree_label(
                            row.worktree.branch_name.as_ref(),
                            &row.worktree.path,
                        ),
                        path: escape_control(&row.worktree.path),
                    })
                })
                .collect(),
            AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { .. } => Vec::new(),
        };
    }

    pub fn flow(&self, id: &str) -> Option<&FlowExecution> {
        self.flows.iter().find(|execution| execution.id == id)
    }

    pub fn build(&self, runs: &[AgentRun]) -> AgentMap {
        let mut ordered: Vec<&AgentRun> = runs.iter().collect();
        ordered
            .sort_by_key(|run| (MapGroup::of(run.state), run.created_at_ms, run.run_id.to_hex()));
        let flows: Vec<&FlowExecution> = self
            .flows
            .iter()
            .filter(|execution| ordered.iter().any(|run| flow_covers(execution, run)))
            .collect();
        let owned: Vec<&OwnedWorktree> = self
            .owned
            .iter()
            .filter(|owned| ordered.iter().any(|run| run.run_id == owned.run_id))
            .collect();

        let mut nodes = vec![MapNode {
            target: MapTarget::Orchestrator,
            kind: copy::AGENT_MAP_ORCHESTRATOR_KIND,
            label: copy::AGENT_MAP_ORCHESTRATOR_LABEL.to_owned(),
            meta: copy::agent_map_run_count(ordered.len()),
            state: None,
            lit: false,
        }];
        let mut columns =
            vec![Column { rank: 0, title: copy::AGENT_MAP_ORCHESTRATOR_FRAME, nodes: ROOT..1 }];
        let mut rank = 1;
        if !flows.is_empty() {
            let start = nodes.len();
            nodes.extend(flows.iter().map(|execution| MapNode {
                target: MapTarget::Flow(execution.id.clone()),
                kind: copy::AGENT_MAP_FLOW_KIND,
                label: escape_control(&execution.definition.name),
                meta: copy::agent_map_run_count(
                    ordered.iter().filter(|run| flow_covers(execution, run)).count(),
                ),
                state: Some((
                    execution_tone(execution.state),
                    execution_state_label(execution.state),
                )),
                lit: false,
            }));
            columns.push(Column {
                rank,
                title: copy::AGENT_MAP_FLOW_FRAME,
                nodes: start..nodes.len(),
            });
            rank += 1;
        }
        let run_start = nodes.len();
        nodes.extend(ordered.iter().map(|run| MapNode {
            target: MapTarget::Run(run.run_id),
            kind: run_kind_label(run.kind),
            label: run_title(run),
            meta: run_meta(run),
            state: Some((run_state_tone(run.state), run_state_label(run.state))),
            lit: MapGroup::of(run.state) == MapGroup::Running,
        }));
        let mut cursor = run_start;
        for group in MapGroup::EVERY {
            let size = ordered.iter().filter(|run| MapGroup::of(run.state) == group).count();
            if size > 0 {
                columns.push(Column { rank, title: group.title(), nodes: cursor..cursor + size });
                cursor += size;
            }
        }
        rank += 1;
        let worktree_start = nodes.len();
        nodes.extend(owned.iter().map(|owned| MapNode {
            target: MapTarget::Worktree,
            kind: copy::AGENT_MAP_WORKTREE_KIND,
            label: owned.label.clone(),
            meta: owned.path.clone(),
            state: None,
            lit: false,
        }));
        if nodes.len() > worktree_start {
            columns.push(Column {
                rank,
                title: copy::AGENT_MAP_WORKTREE_FRAME,
                nodes: worktree_start..nodes.len(),
            });
        }

        let run_index = |id: AgentRunId| {
            ordered.iter().position(|run| run.run_id == id).map(|at| run_start + at)
        };
        let mut ends: Vec<(usize, usize)> = (0..flows.len()).map(|at| (ROOT, 1 + at)).collect();
        ends.extend(ordered.iter().enumerate().map(|(at, run)| {
            let source = flows
                .iter()
                .position(|execution| flow_covers(execution, run))
                .map_or(ROOT, |flow| 1 + flow);
            (source, run_start + at)
        }));
        ends.extend(owned.iter().enumerate().filter_map(|(at, owned)| {
            run_index(owned.run_id).map(|run| (run, worktree_start + at))
        }));

        let (rects, frames) = layout(&columns, nodes.len());
        let routes = route_edges(&rects, &ends);
        let edges = ends
            .iter()
            .map(|(from, to)| SceneEdge {
                from: *from,
                to: *to,
                dash: None,
                label: None,
                pinned: None,
                lit: nodes.get(*to).is_some_and(|node| node.lit),
                directed: true,
            })
            .collect();
        let scene =
            Scene::new((0..rects.len()).collect(), rects, edges, frames).with_routes(routes);
        AgentMap { nodes, scene }
    }

    pub fn settle(&mut self, size: Point2, map: &AgentMap) {
        self.canvas.settle(MAP_CANVAS_ID, size, map.scene.bounds);
    }

    pub fn end_drag<'a>(&mut self, map: &'a AgentMap) -> Option<&'a MapTarget> {
        let click = self.canvas.end_drag()?;
        let slot = hit_test(&map.scene.nodes, self.canvas.viewport().to_world(click))?;
        map.nodes.get(slot).map(|node| &node.target)
    }
}
