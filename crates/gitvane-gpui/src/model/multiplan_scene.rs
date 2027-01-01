use crate::symbols;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanDependency, MultiplanDependencyKind, MultiplanPr, MultiplanStanding,
};

use super::constellation::FRAME_HEADER_PX;
use super::edge_router::route_edges;
use super::multiplan::{build_steps, cell_rect, on_critical_edge, repository_label};
use super::node_canvas::{Anchor, FIT_MIN_SCALE, Point2, Rect, Scene, SceneEdge, SceneFrame};
use crate::copy;
use crate::theme;
use texts::Label;

fn edge_label(
    edge: &MultiplanDependency,
    prs: &HashMap<&str, &MultiplanPr>,
    waiting: &BTreeSet<(&str, &str)>,
    relates: bool,
) -> Label {
    let rationale: Label = match (&edge.evidence, edge.kind) {
        (Some(evidence), _) => truncated(evidence).into(),
        (None, MultiplanDependencyKind::Stack) => copy::MULTIPLAN_EDGE_STACK.into(),
        (None, MultiplanDependencyKind::Production) => copy::MULTIPLAN_EDGE_PRODUCTION.into(),
        (None, MultiplanDependencyKind::Relates) => copy::MULTIPLAN_EDGE_RELATES.into(),
        (None, MultiplanDependencyKind::MergeFirst) => copy::MULTIPLAN_EDGE_MERGE_FIRST.into(),
    };
    match (prs.get(edge.from_pr_id.as_str()), relates) {
        (Some(blocker), false)
            if waiting.contains(&(edge.to_pr_id.as_str(), edge.from_pr_id.as_str())) =>
        {
            let blocker = blocker.key.clone();
            Label::sentence(move || copy::multiplan_edge_blocked(&rationale, &blocker))
        }
        (None, false) => Label::sentence(move || copy::multiplan_edge_blocker_unknown(&rationale)),
        (Some(_), false) | (Some(_), true) | (None, true) => rationale,
    }
}

fn truncated(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(theme::MULTIPLAN_EDGE_LABEL_MAX_CHARS).collect();
    match chars.next() {
        Some(_) => format!("{head}{}", symbols::REF_LABEL_ELLIPSIS),
        None => head,
    }
}

fn labelled_gap_px(column: usize, widened: &BTreeSet<usize>) -> f32 {
    let extra = theme::MULTIPLAN_LABELLED_COLUMN_GAP_PX - theme::MULTIPLAN_COLUMN_GAP_PX;
    widened.range(..column).count() as f32 * extra
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiplanLens {
    All,
    Next,
    Running,
    Blocked,
    NeedsMe,
    Failing,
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
    pub fn build(analysis: &MultiplanAnalysis, standings: &[MultiplanStanding]) -> Self {
        let graph = &analysis.graph;
        let critical = graph.critical_path.as_ref().filter(|path| path.minutes > 0);
        let waiting: BTreeSet<(&str, &str)> = standings
            .iter()
            .flat_map(|held| held.waits_on.iter().map(|id| (held.pr_id.as_str(), id.as_str())))
            .collect();
        let steps = build_steps(graph);
        let mut visible: Vec<(usize, &MultiplanPr)> =
            graph.nodes.iter().zip(steps).map(|(pr, step)| (step, pr)).collect();
        visible.sort_by_cached_key(|(step, pr)| (*step, repository_label(pr).name));
        let mut column = 0;
        let mut previous_step: Option<usize> = None;
        let mut bands: BTreeMap<String, BTreeMap<usize, Vec<usize>>> = BTreeMap::new();
        let mut slot_column = vec![0usize; visible.len()];
        for (slot, (step, pr)) in visible.iter().enumerate() {
            if previous_step.is_some_and(|previous| previous != *step) {
                column += 1;
            }
            previous_step = Some(*step);
            slot_column[slot] = column;
            bands
                .entry(repository_label(pr).name)
                .or_default()
                .entry(column)
                .or_default()
                .push(slot);
        }
        let mut placed: Vec<(usize, Rect)> = Vec::with_capacity(visible.len());
        let mut band_base = 0;
        let header = (FRAME_HEADER_PX + theme::SPACE_8_PX) / FIT_MIN_SCALE
            - theme::MULTIPLAN_HULL_PADDING_PX;
        let mut band_offset = header;
        for columns in bands.values() {
            let rows = columns.values().map(Vec::len).fold(0, usize::max);
            for (column, slots) in columns {
                placed.extend(slots.iter().enumerate().map(|(row, slot)| {
                    let mut rect = cell_rect((*column, band_base + row));
                    rect.y += band_offset;
                    (*slot, rect)
                }));
            }
            band_base += rows + theme::MULTIPLAN_BAND_GAP_ROWS;
            band_offset += header;
        }
        placed.sort_by_key(|(slot, _)| *slot);
        let base_rects: Vec<Rect> = placed.into_iter().map(|(_, rect)| rect).collect();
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
                        label: Some(edge_label(edge, &prs, &waiting, relates)),
                        pinned: None,
                        lit: !relates && on_critical_edge(critical, edge),
                        directed: !relates,
                    },
                ))
            })
            .unzip();
        let widened: BTreeSet<usize> = ends
            .iter()
            .flat_map(|(from, to)| {
                let (left, right) = (slot_column[*from], slot_column[*to]);
                left.min(right)..left.max(right)
            })
            .collect();
        let rects: Vec<Rect> = base_rects
            .iter()
            .enumerate()
            .map(|(slot, rect)| Rect {
                x: rect.x + labelled_gap_px(slot_column[slot], &widened),
                ..*rect
            })
            .collect();
        let mut hulls: BTreeMap<String, Rect> = BTreeMap::new();
        for ((_, pr), rect) in visible.iter().zip(&rects) {
            hulls
                .entry(repository_label(pr).name)
                .and_modify(|hull| *hull = hull.union(rect))
                .or_insert(*rect);
        }
        let span = rects.iter().copied().reduce(|left, right| left.union(&right));
        let lane = |hull: Rect| {
            let rect = span
                .map_or(hull, |span| Rect::new(span.x, hull.y, span.width, hull.height))
                .inflated(theme::MULTIPLAN_HULL_PADDING_PX);
            Rect::new(rect.x, rect.y - header, rect.width, rect.height + header)
        };
        let frames =
            hulls.into_iter().map(|(title, hull)| SceneFrame { rect: lane(hull), title }).collect();
        let routes = route_edges(&rects, &ends);
        let cards = visible
            .iter()
            .map(|(step, pr)| MultiplanSceneCard { pr_id: pr.id.clone(), step: *step })
            .collect();
        let scene =
            Scene::new((0..rects.len()).collect(), rects, edges, frames).with_routes(routes);
        Self { cards, scene }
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
