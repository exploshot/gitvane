use std::borrow::Cow;

use shared_types::flow::{FlowDefinition, FlowPosition};
use workspace_runtime::flows;

use super::edge_router::{arrow_bounds, route_edges, settle, wire_spans};
use super::flow_edits::moved_position;
use super::node_canvas::{
    FLOW_FIT_MAX_SCALE, HALF, PanZoom, Point2, Rect, Scene, SceneEdge, Viewport, hit_test,
};
use crate::copy;
use crate::theme;
use texts::Label;

fn slot_of(definition: &FlowDefinition, id: &str) -> Option<usize> {
    definition.nodes.iter().position(|node| node.id == id)
}

fn wired_edges(definition: &FlowDefinition) -> Vec<(usize, usize, &str)> {
    definition
        .edges
        .iter()
        .filter_map(|edge| {
            Some((
                slot_of(definition, &edge.from)?,
                slot_of(definition, &edge.to)?,
                edge.outcome.as_str(),
            ))
        })
        .collect()
}

pub fn flow_card_height(meta: bool, label_lines: usize) -> f32 {
    let rows = [
        theme::FLOW_NODE_KIND_ROW_PX,
        theme::FLOW_NODE_LABEL_ROW_PX * label_lines as f32,
        theme::FLOW_NODE_META_ROW_PX,
    ];
    let shown = if meta { rows.len() } else { rows.len() - 1 };
    let gaps = (shown - 1) as f32 * theme::SPACE_4_PX;
    rows.iter().take(shown).sum::<f32>() + gaps + 2.0 * (theme::SPACE_8_PX + 1.0)
}

pub fn flow_scene(definition: &FlowDefinition) -> Scene {
    let ids = (0..definition.nodes.len()).collect();
    let nodes: Vec<Rect> = definition
        .nodes
        .iter()
        .map(|node| {
            Rect::new(
                node.position.x as f32,
                node.position.y as f32,
                theme::FLOW_NODE_WIDTH_PX,
                flow_card_height(true, theme::FLOW_NODE_LABEL_LINES),
            )
        })
        .collect();
    let wired = wired_edges(definition);
    let ends: Vec<(usize, usize)> = wired.iter().map(|(from, to, _)| (*from, *to)).collect();
    let edges = wired
        .into_iter()
        .map(|(from, to, outcome)| SceneEdge {
            from,
            to,
            dash: None,
            label: copy::flow_outcome_text(outcome).map(Label::from),
            pinned: None,
            lit: false,
            directed: true,
        })
        .collect();
    Scene::new(ids, nodes.clone(), edges, Vec::new()).with_routes(route_edges(&nodes, &ends))
}

pub struct FlowPort {
    pub slot: usize,
    pub outcome: &'static str,
    pub label: Option<String>,
    pub rect: Rect,
    pub start: Point2,
}

fn handle(at: Point2, size: f32) -> Rect {
    let half = size * HALF;
    Rect::new(at.0 - half, at.1 - half, size, size)
}

impl FlowPort {
    fn handle(slot: usize, outcome: &'static str, at: Point2) -> Self {
        Self { slot, outcome, label: None, rect: handle(at, theme::FLOW_PORT_HANDLE_PX), start: at }
    }
}

pub fn flow_ports(
    definition: &FlowDefinition,
    scene: &Scene,
    viewport: &Viewport,
) -> Vec<FlowPort> {
    let wired = wired_edges(definition);
    let routes: Vec<Option<Vec<Point2>>> = (0..wired.len())
        .map(|edge| {
            Some(scene.route(edge)?.iter().map(|point| viewport.to_screen(*point)).collect())
        })
        .collect();
    let ends: Vec<(usize, usize, &str, &[Point2])> = wired
        .iter()
        .zip(&routes)
        .filter_map(|((from, to, outcome), route)| Some((*from, *to, *outcome, route.as_deref()?)))
        .collect();
    let pitch = theme::FLOW_PORT_HEIGHT_PX + theme::SPACE_4_PX;
    let mut ports = Vec::new();
    for (slot, (node, world)) in definition.nodes.iter().zip(&scene.nodes).enumerate() {
        let rect = viewport.screen_rect(world);
        let mut blocked: Vec<Rect> = ends
            .iter()
            .filter(|(_, to, _, _)| *to == slot)
            .filter_map(|(_, _, _, route)| {
                arrow_bounds(
                    route,
                    theme::CANVAS_ARROW_LENGTH_PX,
                    theme::CANVAS_ARROW_HALF_WIDTH_PX,
                )
            })
            .collect();
        let mut open = Vec::new();
        for &outcome in flows::outcomes(node.kind) {
            let exit = ends
                .iter()
                .find(|(from, _, name, _)| *from == slot && *name == outcome)
                .and_then(|(_, _, _, route)| route.first().copied());
            match exit {
                Some(at) => {
                    blocked.push(handle(at, theme::FLOW_PORT_HANDLE_PX));
                    ports.push(FlowPort::handle(slot, outcome, at));
                }
                None => open.push(outcome),
            }
        }
        blocked.extend(
            ends.iter()
                .filter(|(from, _, _, _)| *from == slot)
                .flat_map(|(_, _, _, route)| wire_spans(route)),
        );
        let mut next = rect.center().1 - open.len().saturating_sub(1) as f32 * pitch * HALF;
        let mut above = next - pitch;
        for outcome in open {
            let label = copy::flow_outcome_label(outcome);
            let width = label.chars().count() as f32 * theme::CANVAS_LABEL_CHAR_PX
                + 2.0 * theme::SPACE_6_PX;
            let chip = |middle: f32| {
                Rect::new(
                    rect.right() - theme::FLOW_PORT_OVERLAP_PX,
                    middle - theme::FLOW_PORT_HEIGHT_PX * HALF,
                    width,
                    theme::FLOW_PORT_HEIGHT_PX,
                )
            };
            let gap = theme::SPACE_4_PX;
            let below = settle(blocked.iter(), chip(next), gap, true);
            let settled = if below.bottom() > rect.bottom() {
                let up = settle(blocked.iter(), chip(above), gap, false);
                above = up.center().1 - pitch;
                up
            } else {
                next = below.center().1 + pitch;
                below
            };
            let port = if settled.y < rect.y {
                let free = handle((rect.right(), rect.center().1), theme::FLOW_PORT_HANDLE_PX);
                let at = settle(blocked.iter(), free, gap, true).center();
                FlowPort::handle(slot, outcome, at)
            } else {
                FlowPort {
                    slot,
                    outcome,
                    label: Some(label),
                    rect: settled,
                    start: (rect.right(), settled.center().1),
                }
            };
            blocked.push(port.rect);
            ports.push(port);
        }
    }
    ports
}

fn port_at(ports: &[FlowPort], point: Point2) -> Option<usize> {
    let handles: Vec<Point2> =
        ports.iter().filter(|port| port.label.is_none()).map(|port| port.start).collect();
    ports.iter().rposition(|port| match port.label {
        Some(_) => port.rect.contains(point),
        None => {
            let size = handles
                .iter()
                .filter(|other| **other != port.start)
                .map(|other| (other.0 - port.start.0).abs().max((other.1 - port.start.1).abs()))
                .fold(theme::FLOW_PORT_HIT_PX, f32::min)
                .max(theme::FLOW_PORT_HANDLE_PX);
            handle(port.start, size).contains(point)
        }
    })
}

enum Gesture {
    Pan,
    Move { slot: usize, origin: FlowPosition, shift: Point2 },
    Wire { slot: usize, outcome: &'static str, anchor: Point2, at: Point2 },
}

pub enum DragOutcome {
    Idle,
    Selected(usize),
    Moved { slot: usize, position: FlowPosition },
    Connected { from: usize, outcome: &'static str, to: usize },
}

pub struct FlowCanvasSession {
    pan_zoom: PanZoom,
    definition: Option<FlowDefinition>,
    scene: Scene,
    gesture: Gesture,
    read_only: bool,
    path: Vec<String>,
}

impl Default for FlowCanvasSession {
    fn default() -> Self {
        Self {
            pan_zoom: PanZoom::with_fit_max(FLOW_FIT_MAX_SCALE),
            definition: None,
            scene: Scene::default(),
            gesture: Gesture::Pan,
            read_only: false,
            path: Vec::new(),
        }
    }
}

impl FlowCanvasSession {
    pub fn viewport(&self) -> &Viewport {
        self.pan_zoom.viewport()
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn settle(
        &mut self,
        key: &str,
        size: Point2,
        definition: &FlowDefinition,
        read_only: bool,
    ) {
        self.read_only = read_only;
        let shown = match &self.gesture {
            Gesture::Move { slot, origin, shift } => {
                let mut moved = definition.clone();
                if let Some(node) = moved.nodes.get_mut(*slot) {
                    let delta = (
                        shift.0 / self.pan_zoom.viewport().scale,
                        shift.1 / self.pan_zoom.viewport().scale,
                    );
                    node.position = moved_position(origin, delta);
                }
                Cow::Owned(moved)
            }
            Gesture::Pan | Gesture::Wire { .. } => Cow::Borrowed(definition),
        };
        if self.definition.as_ref() != Some(shown.as_ref()) {
            self.scene = flow_scene(&shown);
            self.definition = Some(shown.into_owned());
            self.light_path();
        }
        self.pan_zoom.settle(key, size, self.scene.bounds);
    }

    pub fn show_path(&mut self, path: Vec<String>) {
        if self.path != path {
            self.path = path;
            self.light_path();
        }
    }

    fn light_path(&mut self) {
        let Some(definition) = &self.definition else {
            return;
        };
        for edge in &mut self.scene.edges {
            let ends = definition.nodes.get(edge.from).zip(definition.nodes.get(edge.to));
            edge.lit = ends.is_some_and(|(from, to)| {
                self.path.windows(2).any(|pair| pair[0] == from.id && pair[1] == to.id)
            });
        }
    }

    pub fn pan_zoom(&mut self) -> &mut PanZoom {
        &mut self.pan_zoom
    }

    fn grab(&self, point: Point2) -> Gesture {
        let Some(definition) = self.definition.as_ref().filter(|_| !self.read_only) else {
            return Gesture::Pan;
        };
        let ports = flow_ports(definition, &self.scene, self.pan_zoom.viewport());
        if let Some(port) = port_at(&ports, point).and_then(|index| ports.get(index)) {
            return Gesture::Wire {
                slot: port.slot,
                outcome: port.outcome,
                anchor: self.pan_zoom.viewport().to_world(port.start),
                at: point,
            };
        }
        match hit_test(&self.scene.nodes, self.pan_zoom.viewport().to_world(point))
            .and_then(|slot| definition.nodes.get(slot).map(|node| (slot, node)))
        {
            Some((slot, node)) => {
                Gesture::Move { slot, origin: node.position.clone(), shift: (0.0, 0.0) }
            }
            None => Gesture::Pan,
        }
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.pan_zoom.begin_drag(point);
        self.gesture = self.grab(point);
    }

    pub fn drag_to(&mut self, point: Point2) {
        let pans = matches!(self.gesture, Gesture::Pan);
        if let Some((dx, dy)) = self.pan_zoom.drag_to(point, pans) {
            match &mut self.gesture {
                Gesture::Pan => {}
                Gesture::Move { shift, .. } => *shift = (shift.0 + dx, shift.1 + dy),
                Gesture::Wire { at, .. } => *at = point,
            }
        }
    }

    pub fn wire_preview(&self) -> Option<(Point2, Point2)> {
        match &self.gesture {
            Gesture::Wire { anchor, at, .. } => {
                Some((self.pan_zoom.viewport().to_screen(*anchor), *at))
            }
            Gesture::Pan | Gesture::Move { .. } => None,
        }
    }

    pub fn wire_origin(&self) -> Option<(usize, &'static str)> {
        match &self.gesture {
            Gesture::Wire { slot, outcome, .. } => Some((*slot, *outcome)),
            Gesture::Pan | Gesture::Move { .. } => None,
        }
    }

    pub fn end_drag(&mut self) -> DragOutcome {
        let click = self.pan_zoom.end_drag();
        let gesture = std::mem::replace(&mut self.gesture, Gesture::Pan);
        if let Some(start) = click {
            return match hit_test(&self.scene.nodes, self.pan_zoom.viewport().to_world(start))
                .and_then(|slot| self.scene.ids.get(slot).copied())
            {
                Some(index) => DragOutcome::Selected(index),
                None => DragOutcome::Idle,
            };
        }
        match gesture {
            Gesture::Pan => DragOutcome::Idle,
            Gesture::Move { slot, origin, shift } => {
                let delta = (
                    shift.0 / self.pan_zoom.viewport().scale,
                    shift.1 / self.pan_zoom.viewport().scale,
                );
                DragOutcome::Moved { slot, position: moved_position(&origin, delta) }
            }
            Gesture::Wire { slot, outcome, at, .. } => {
                match hit_test(&self.scene.nodes, self.pan_zoom.viewport().to_world(at)) {
                    Some(to) => DragOutcome::Connected { from: slot, outcome, to },
                    None => DragOutcome::Idle,
                }
            }
        }
    }

    pub fn reveal(&mut self, node: usize) {
        if let Some(rect) = self.scene.rect_of(node).copied() {
            self.pan_zoom.reveal(rect);
        }
    }
}
