use std::collections::{BTreeMap, BTreeSet, HashMap};

use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanCiStatus, MultiplanPr, MultiplanPrStatus,
};

use super::edge_router::route_edges;
use super::multiplan::{
    build_steps, cell_rect, needs_you_bucket, on_critical_edge, repository_label,
};
use super::node_canvas::{Rect, Scene, SceneEdge, SceneFrame, step_target};
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiplanLens {
    All,
    NeedsMe,
    Blocked,
    FailingCi,
    CriticalPath,
    Repository(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanSceneCard {
    pub pr_id: String,
    pub step: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiplanScene {
    pub cards: Vec<MultiplanSceneCard>,
    pub scene: Scene,
}

impl MultiplanScene {
    pub fn build(analysis: &MultiplanAnalysis, lens: &MultiplanLens) -> Self {
        let graph = &analysis.graph;
        let critical = graph.critical_path.as_ref().filter(|path| path.minutes > 0);
        let needs_me: BTreeSet<&str> = analysis
            .board
            .iter()
            .filter(|group| needs_you_bucket(group.bucket))
            .flat_map(|group| group.pr_ids.iter().map(String::as_str))
            .collect();
        let unmerged: BTreeSet<&str> = graph
            .nodes
            .iter()
            .filter(|pr| pr.status != MultiplanPrStatus::Merged)
            .map(|pr| pr.id.as_str())
            .collect();
        let blocked: BTreeSet<&str> = graph
            .blocking_edges
            .iter()
            .filter(|edge| unmerged.contains(edge.from_pr_id.as_str()))
            .map(|edge| edge.to_pr_id.as_str())
            .collect();
        let admits = |pr: &MultiplanPr| match lens {
            MultiplanLens::All => true,
            MultiplanLens::NeedsMe => needs_me.contains(pr.id.as_str()),
            MultiplanLens::Blocked => blocked.contains(pr.id.as_str()),
            MultiplanLens::FailingCi => pr.ci == MultiplanCiStatus::Red,
            MultiplanLens::CriticalPath => {
                critical.is_some_and(|path| path.pr_ids.iter().any(|id| id == &pr.id))
            }
            MultiplanLens::Repository(name) => &repository_label(pr).name == name,
        };
        let steps = build_steps(graph);
        let mut visible: Vec<(usize, &MultiplanPr)> = graph
            .nodes
            .iter()
            .zip(steps)
            .filter(|(pr, _)| admits(pr))
            .map(|(pr, step)| (step, pr))
            .collect();
        visible.sort_by_cached_key(|(step, pr)| (*step, repository_label(pr).name));
        let mut column = 0;
        let mut previous_step: Option<usize> = None;
        let mut bands: BTreeMap<String, BTreeMap<usize, Vec<usize>>> = BTreeMap::new();
        for (slot, (step, pr)) in visible.iter().enumerate() {
            if previous_step.is_some_and(|previous| previous != *step) {
                column += 1;
            }
            previous_step = Some(*step);
            bands
                .entry(repository_label(pr).name)
                .or_default()
                .entry(column)
                .or_default()
                .push(slot);
        }
        let mut placed: Vec<(usize, Rect)> = Vec::with_capacity(visible.len());
        let mut band_base = 0;
        for columns in bands.values() {
            let rows = columns.values().map(Vec::len).fold(0, usize::max);
            for (column, slots) in columns {
                placed.extend(
                    slots
                        .iter()
                        .enumerate()
                        .map(|(row, slot)| (*slot, cell_rect((*column, band_base + row)))),
                );
            }
            band_base += rows + theme::MULTIPLAN_BAND_GAP_ROWS;
        }
        placed.sort_by_key(|(slot, _)| *slot);
        let rects: Vec<Rect> = placed.into_iter().map(|(_, rect)| rect).collect();
        let slot: HashMap<&str, usize> =
            visible.iter().enumerate().map(|(slot, (_, pr))| (pr.id.as_str(), slot)).collect();
        let tagged = graph
            .blocking_edges
            .iter()
            .map(|edge| (edge, false))
            .chain(graph.relates_edges.iter().map(|edge| (edge, true)));
        let (ends, edges): (Vec<(usize, usize)>, Vec<SceneEdge>) = tagged
            .filter_map(|(edge, relates)| {
                let from = *slot.get(edge.from_pr_id.as_str())?;
                let to = *slot.get(edge.to_pr_id.as_str())?;
                Some((
                    (from, to),
                    SceneEdge {
                        from,
                        to,
                        dash: relates.then_some(theme::MULTIPLAN_RELATES_DASH_PX),
                        label: None,
                        pinned: None,
                        lit: !relates && on_critical_edge(critical, edge),
                        directed: !relates,
                    },
                ))
            })
            .unzip();
        let mut hulls: BTreeMap<String, Rect> = BTreeMap::new();
        for ((_, pr), rect) in visible.iter().zip(&rects) {
            hulls
                .entry(repository_label(pr).name)
                .and_modify(|hull| *hull = hull.union(rect))
                .or_insert(*rect);
        }
        let frames = hulls
            .into_iter()
            .map(|(title, hull)| SceneFrame {
                rect: hull.inflated(theme::MULTIPLAN_HULL_PADDING_PX),
                title,
            })
            .collect();
        let routes = route_edges(&rects, &ends);
        let cards = visible
            .iter()
            .map(|(step, pr)| MultiplanSceneCard { pr_id: pr.id.clone(), step: *step })
            .collect();
        let scene =
            Scene::new((0..rects.len()).collect(), rects, edges, frames).with_routes(routes);
        Self { cards, scene }
    }

    pub fn walk(&self, current: Option<usize>, delta: isize) -> Option<usize> {
        step_target(&self.scene.ids, current, delta)
    }
}
