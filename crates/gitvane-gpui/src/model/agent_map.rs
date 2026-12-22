use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;
use std::rc::Rc;

use shared_types::agent_runtime::{AgentWorktreeAvailability, AgentWorktreeOwnershipSnapshot};
use shared_types::flow::FlowExecution;
use shared_types::{AgentRun, AgentRunId, RunState};

use super::agent_runs::{RunGroup, run_kind_label, run_state_label, run_state_tone, run_title};
use super::edge_router::route_edges;
use super::flow_canvas::flow_card_height;
use super::flow_runs::{execution_state_label, execution_tone};
use super::multiplan::column_rect;
use super::node_canvas::{
    CanvasBounds, MULTIPLAN_FIT_MAX_SCALE, PanZoom, Rect, Scene, SceneEdge, SceneFrame, hit_test,
};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;
use crate::theme;

const ROOT: usize = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapTarget {
    Orchestrator,
    Flow(String),
    Run(AgentRunId),
    Worktree,
    Branch,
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
pub struct MapWorktree {
    pub run_id: Option<AgentRunId>,
    pub label: String,
    pub path: String,
    pub unavailable: bool,
}

#[derive(Debug, Clone)]
pub enum Worktrees {
    Pending,
    Available(Vec<MapWorktree>),
    Unavailable,
}

#[derive(Debug, Clone)]
struct Built {
    signature: Vec<(AgentRunId, u64)>,
    map: Rc<AgentMap>,
}

#[derive(Debug, Clone)]
pub struct AgentMapSession {
    pub canvas: PanZoom,
    pub bounds: CanvasBounds,
    flows: Vec<FlowExecution>,
    worktrees: Worktrees,
    built: Option<Built>,
}

impl Default for AgentMapSession {
    fn default() -> Self {
        Self {
            canvas: PanZoom::with_fit_max(MULTIPLAN_FIT_MAX_SCALE),
            bounds: Rc::new(Cell::new(Rect::default())),
            flows: Vec::new(),
            worktrees: Worktrees::Pending,
            built: None,
        }
    }
}

struct Column {
    rank: usize,
    title: &'static str,
    nodes: std::ops::Range<usize>,
}

fn signature(runs: &[AgentRun]) -> impl Iterator<Item = (AgentRunId, u64)> + '_ {
    runs.iter().map(|run| (run.run_id, run.revision))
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

fn layout(columns: &[Column], count: usize) -> (Vec<Rect>, Vec<SceneFrame>) {
    let card = flow_card_height(true, theme::MULTIPLAN_LABEL_LINES);
    let mut rects = vec![Rect::new(0.0, 0.0, 0.0, 0.0); count];
    let mut frames = Vec::new();
    let mut tops = std::collections::BTreeMap::new();
    for column in columns {
        let top = tops.entry(column.rank).or_insert(0.0_f32);
        let frame = column_rect(column.rank, *top, column.nodes.len());
        for (offset, index) in column.nodes.clone().enumerate() {
            rects[index] = Rect::new(
                frame.x,
                frame.y
                    + theme::MULTIPLAN_COLUMN_HEADER_PX
                    + offset as f32 * (card + theme::SPACE_8_PX),
                frame.width,
                card,
            );
        }
        *top += frame.height + theme::AGENT_MAP_FRAME_GAP_PX;
        frames.push(SceneFrame { rect: frame, title: column.title.to_owned() });
    }
    (rects, frames)
}

impl AgentMapSession {
    pub fn apply(&mut self, flows: Vec<FlowExecution>, ownership: AgentWorktreeOwnershipSnapshot) {
        self.flows = flows;
        self.worktrees = match ownership {
            AgentWorktreeOwnershipSnapshot::Available { rows } => Worktrees::Available(
                rows.into_iter()
                    .map(|row| MapWorktree {
                        run_id: row.owner.map(|owner| owner.run_id),
                        unavailable: row.availability == AgentWorktreeAvailability::Unavailable,
                        label: worktree_label(
                            row.worktree.branch_name.as_ref(),
                            &row.worktree.path,
                        ),
                        path: escape_control(&copy::home_relative(&row.worktree.path)),
                    })
                    .collect(),
            ),
            AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { .. } => Worktrees::Unavailable,
        };
        self.built = None;
        self.canvas.refit_unless_adjusted();
    }

    pub fn load_failed(&mut self) {
        if matches!(self.worktrees, Worktrees::Pending) {
            self.worktrees = Worktrees::Unavailable;
            self.built = None;
        }
    }

    pub fn worktrees(&self) -> &Worktrees {
        &self.worktrees
    }

    pub fn flow(&self, id: &str) -> Option<&FlowExecution> {
        self.flows.iter().find(|execution| execution.id == id)
    }

    pub fn current(&mut self, runs: &[AgentRun]) -> Rc<AgentMap> {
        let current =
            self.built.as_ref().filter(|built| built.signature.iter().copied().eq(signature(runs)));
        if let Some(built) = current {
            return Rc::clone(&built.map);
        }
        let map = Rc::new(self.build(runs));
        self.built = Some(Built { signature: signature(runs).collect(), map: Rc::clone(&map) });
        map
    }

    fn build(&self, runs: &[AgentRun]) -> AgentMap {
        let mut ordered: Vec<&AgentRun> = runs.iter().collect();
        ordered.sort_by_cached_key(|run| {
            (RunGroup::of(run.state), run.created_at_ms, run.run_id.to_hex())
        });
        let run_ids: Vec<String> = ordered.iter().map(|run| run.run_id.to_hex()).collect();
        let covering: Vec<(&FlowExecution, Vec<usize>)> = self
            .flows
            .iter()
            .filter_map(|execution| {
                let covered: Vec<usize> = (0..run_ids.len())
                    .filter(|at| execution.nodes.iter().any(|node| node.has_run(&run_ids[*at])))
                    .collect();
                (!covered.is_empty()).then_some((execution, covered))
            })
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
            vec![Column { rank: 0, title: copy::AGENT_MAP_ORCHESTRATOR_KIND, nodes: ROOT..1 }];
        let mut rank = 1;
        if !covering.is_empty() {
            let start = nodes.len();
            nodes.extend(covering.iter().map(|(execution, covered)| MapNode {
                target: MapTarget::Flow(execution.id.clone()),
                kind: copy::AGENT_MAP_FLOW_KIND,
                label: escape_control(&execution.definition.name),
                meta: copy::agent_map_run_count(covered.len()),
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
            lit: RunGroup::of(run.state) == RunGroup::Active,
        }));
        let mut cursor = run_start;
        for group in RunGroup::EVERY {
            let size = ordered.iter().filter(|run| RunGroup::of(run.state) == group).count();
            if size > 0 {
                columns.push(Column { rank, title: group.title(), nodes: cursor..cursor + size });
                cursor += size;
            }
        }
        rank += 1;
        let worktree_start = nodes.len();
        let sources: Vec<usize> = match &self.worktrees {
            Worktrees::Pending => Vec::new(),
            Worktrees::Available(rows) => {
                nodes.extend(rows.iter().map(|owned| {
                    MapNode {
                        target: MapTarget::Worktree,
                        kind: copy::AGENT_MAP_WORKTREE_KIND,
                        label: owned.label.clone(),
                        meta: owned.path.clone(),
                        state: owned
                            .unavailable
                            .then_some((BadgeTone::Warning, copy::AGENT_MAP_WORKTREE_UNAVAILABLE)),
                        lit: false,
                    }
                }));
                rows.iter()
                    .map(|owned| {
                        owned
                            .run_id
                            .and_then(|id| ordered.iter().position(|run| run.run_id == id))
                            .map_or(ROOT, |run| run_start + run)
                    })
                    .collect()
            }
            Worktrees::Unavailable => {
                nodes.push(MapNode {
                    target: MapTarget::Worktree,
                    kind: copy::AGENT_MAP_WORKTREE_KIND,
                    label: copy::AGENT_MAP_WORKTREE_UNAVAILABLE.to_owned(),
                    meta: String::new(),
                    state: None,
                    lit: false,
                });
                Vec::new()
            }
        };
        if nodes.len() > worktree_start {
            columns.push(Column {
                rank,
                title: copy::AGENT_MAP_WORKTREE_FRAME,
                nodes: worktree_start..nodes.len(),
            });
        }

        let target_start = nodes.len();
        let branches: BTreeSet<&str> = covering
            .iter()
            .map(|(execution, _)| execution.package.target_branch.as_str())
            .collect();
        nodes.extend(branches.iter().map(|branch| MapNode {
            target: MapTarget::Branch,
            kind: copy::AGENT_MAP_TARGET_KIND,
            label: escape_control(branch),
            meta: String::new(),
            state: None,
            lit: false,
        }));
        if nodes.len() > target_start {
            columns.push(Column {
                rank,
                title: copy::AGENT_MAP_TARGET_FRAME,
                nodes: target_start..nodes.len(),
            });
        }

        let mut ends: Vec<(usize, usize)> = (0..covering.len()).map(|at| (ROOT, 1 + at)).collect();
        ends.extend(covering.iter().enumerate().filter_map(|(flow, (execution, _))| {
            let branch = execution.package.target_branch.as_str();
            let at = branches.iter().position(|known| *known == branch)?;
            Some((1 + flow, target_start + at))
        }));
        ends.extend((0..ordered.len()).map(|at| {
            let source = covering
                .iter()
                .position(|(_, covered)| covered.contains(&at))
                .map_or(ROOT, |flow| 1 + flow);
            (source, run_start + at)
        }));
        ends.extend(sources.iter().enumerate().map(|(at, from)| (*from, worktree_start + at)));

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

    pub fn end_drag<'a>(&mut self, map: &'a AgentMap) -> Option<&'a MapTarget> {
        let click = self.canvas.end_drag()?;
        let slot = hit_test(&map.scene.nodes, self.canvas.viewport().to_world(click))?;
        map.nodes.get(slot).map(|node| &node.target)
    }
}
