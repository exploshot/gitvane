use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanCiStatus, MultiplanDependency, MultiplanDependencyKind,
    MultiplanPr, MultiplanPrStatus,
};

use super::edge_router::route_edges;
use super::multiplan::{
    build_steps, cell_rect, needs_you_bucket, on_critical_edge, repository_label,
};
use super::node_canvas::{Anchor, Point2, Rect, Scene, SceneEdge, SceneFrame, step_target};
use crate::copy;
use crate::theme;

fn edge_label(
    edge: &MultiplanDependency,
    prs: &HashMap<&str, &MultiplanPr>,
    unmerged: &BTreeSet<&str>,
    relates: bool,
) -> String {
    let rationale = match (&edge.evidence, edge.kind) {
        (Some(evidence), _) => truncated(evidence),
        (None, MultiplanDependencyKind::Stack) => copy::MULTIPLAN_EDGE_STACK.to_owned(),
        (None, MultiplanDependencyKind::Production) => copy::MULTIPLAN_EDGE_PRODUCTION.to_owned(),
        (None, MultiplanDependencyKind::Relates) => copy::MULTIPLAN_EDGE_RELATES.to_owned(),
        (None, MultiplanDependencyKind::MergeFirst) => copy::MULTIPLAN_EDGE_MERGE_FIRST.to_owned(),
    };
    match (prs.get(edge.from_pr_id.as_str()), relates) {
        (Some(blocker), false) if unmerged.contains(blocker.id.as_str()) => {
            copy::multiplan_edge_blocked(&rationale, &blocker.key)
        }
        (None, false) => copy::multiplan_edge_blocker_unknown(&rationale),
        (Some(_), false) | (Some(_), true) | (None, true) => rationale,
    }
}

fn truncated(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(theme::MULTIPLAN_EDGE_LABEL_MAX_CHARS).collect();
    match chars.next() {
        Some(_) => format!("{head}{}", copy::REF_LABEL_ELLIPSIS),
        None => head,
    }
}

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
pub struct SceneBlend {
    pub scene: MultiplanScene,
    pub opacity: Vec<f32>,
    pub departed: Vec<usize>,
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
        let prs: HashMap<&str, &MultiplanPr> =
            graph.nodes.iter().map(|pr| (pr.id.as_str(), pr)).collect();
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
                        label: Some(edge_label(edge, &prs, &unmerged, relates)),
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

    pub fn slot_of(&self, pr_id: &str) -> Option<usize> {
        self.cards.iter().position(|card| card.pr_id == pr_id)
    }

    pub fn carried_anchor(&self, to: &Self, world: Point2) -> Option<(Point2, Point2)> {
        let anchor = Anchor::at(&self.scene.nodes, world)?;
        let card = self.cards.get(anchor.node)?;
        let carried = Anchor { node: to.slot_of(&card.pr_id)?, fraction: anchor.fraction };
        Some((anchor.world_point(&self.scene.nodes)?, carried.world_point(&to.scene.nodes)?))
    }

    pub fn translated(&self, (dx, dy): Point2) -> Self {
        let shift = |rect: &Rect| Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
        let frames = self
            .scene
            .frames
            .iter()
            .map(|frame| SceneFrame { rect: shift(&frame.rect), title: frame.title.clone() })
            .collect();
        let nodes = self.scene.nodes.iter().map(shift).collect();
        let scene = Scene::new(self.scene.ids.clone(), nodes, self.scene.edges.clone(), frames);
        Self { cards: self.cards.clone(), scene }
    }

    pub fn blend(&self, from: &Self, progress: f32) -> SceneBlend {
        let before: HashMap<&str, &Rect> = from
            .cards
            .iter()
            .zip(&from.scene.nodes)
            .map(|(card, rect)| (card.pr_id.as_str(), rect))
            .collect();
        let present: HashSet<&str> = self.cards.iter().map(|card| card.pr_id.as_str()).collect();
        let mut rects = Vec::with_capacity(self.cards.len());
        let mut opacity = Vec::with_capacity(self.cards.len());
        for (card, target) in self.cards.iter().zip(&self.scene.nodes) {
            match before.get(card.pr_id.as_str()) {
                Some(origin) => {
                    rects.push(origin.lerp(target, progress));
                    opacity.push(1.0);
                }
                None => {
                    rects.push(*target);
                    opacity.push(progress);
                }
            }
        }
        let departed: Vec<usize> = from
            .cards
            .iter()
            .enumerate()
            .filter(|(_, card)| !present.contains(card.pr_id.as_str()))
            .map(|(slot, _)| slot)
            .collect();
        for slot in &departed {
            rects.extend(from.scene.nodes.get(*slot));
            opacity.push(1.0 - progress);
        }
        let ends: Vec<(usize, usize)> =
            self.scene.edges.iter().map(|edge| (edge.from, edge.to)).collect();
        let routes = route_edges(&rects, &ends);
        let frames = self
            .scene
            .frames
            .iter()
            .map(|frame| {
                let origin = from.scene.frames.iter().find(|old| old.title == frame.title);
                SceneFrame {
                    rect: origin.map_or(frame.rect, |old| old.rect.lerp(&frame.rect, progress)),
                    title: frame.title.clone(),
                }
            })
            .collect();
        let cards = self
            .cards
            .iter()
            .cloned()
            .chain(departed.iter().filter_map(|slot| from.cards.get(*slot).cloned()))
            .collect();
        let scene = Scene::new((0..rects.len()).collect(), rects, self.scene.edges.clone(), frames)
            .with_routes(routes);
        SceneBlend { scene: Self { cards, scene }, opacity, departed }
    }
}
