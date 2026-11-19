use std::borrow::Cow;

use shared_types::flow::{FlowDefinition, FlowNode, FlowPosition};
use workspace_runtime::flows;

use super::edge_router::{arrow_bounds, route_edges, settle, wire_spans};
use super::flow_edits::moved_position;
use super::node_canvas::{
    CanvasInteraction, FLOW_FIT_MAX_SCALE, HALF, MINIMAP_FIT_RESERVE_PX, Point2, Rect, Scene,
    SceneEdge, Viewport, hit_test, step_target,
};
use crate::copy;
use crate::theme;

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

fn has_meta(node: &FlowNode) -> bool {
    node.settings.role.is_some() || node.settings.provider.is_some()
}

fn node_height(node: &FlowNode) -> f32 {
    let rows =
        [theme::FLOW_NODE_KIND_ROW_PX, theme::FLOW_NODE_LABEL_ROW_PX, theme::FLOW_NODE_META_ROW_PX];
    let shown = if has_meta(node) { rows.len() } else { rows.len() - 1 };
    let gaps = (shown - 1) as f32 * theme::CANVAS_CARD_GAP_PX;
    rows.iter().take(shown).sum::<f32>() + gaps + 2.0 * (theme::CANVAS_CARD_PADDING_PX + 1.0)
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
                node_height(node),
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
            label: copy::flow_outcome_text(outcome).map(str::to_owned),
            pinned: None,
            lit: false,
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
    let pitch = theme::FLOW_PORT_HEIGHT_PX + theme::CANVAS_LABEL_GAP_PX;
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
                    ports.push(FlowPort {
                        slot,
                        outcome,
                        label: None,
                        rect: handle(at, theme::FLOW_PORT_HANDLE_PX),
                        start: at,
                    });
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
                + 2.0 * theme::FLOW_PORT_PADDING_X_PX;
            let chip = |middle: f32| {
                Rect::new(
                    rect.right() - theme::FLOW_PORT_OVERLAP_PX,
                    middle - theme::FLOW_PORT_HEIGHT_PX * HALF,
                    width,
                    theme::FLOW_PORT_HEIGHT_PX,
                )
            };
            let gap = theme::CANVAS_LABEL_GAP_PX;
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
                FlowPort {
                    slot,
                    outcome,
                    label: None,
                    rect: handle(at, theme::FLOW_PORT_HANDLE_PX),
                    start: at,
                }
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

pub fn step_node(count: usize, current: Option<usize>, delta: isize) -> Option<usize> {
    let order: Vec<usize> = (0..count).collect();
    step_target(&order, current, delta)
}

pub struct FlowCanvasSession {
    viewport: Viewport,
    interaction: CanvasInteraction,
    fitted_flow: Option<String>,
    definition: Option<FlowDefinition>,
    scene: Scene,
    gesture: Gesture,
}

impl Default for FlowCanvasSession {
    fn default() -> Self {
        Self {
            viewport: Viewport::new((0.0, 0.0)),
            interaction: CanvasInteraction::default(),
            fitted_flow: None,
            definition: None,
            scene: Scene::default(),
            gesture: Gesture::Pan,
        }
    }
}

impl FlowCanvasSession {
    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn settle(&mut self, flow_id: &str, size: Point2, definition: &FlowDefinition) {
        let shown = match &self.gesture {
            Gesture::Move { slot, origin, shift } => {
                let mut moved = definition.clone();
                if let Some(node) = moved.nodes.get_mut(*slot) {
                    let delta = (shift.0 / self.viewport.scale, shift.1 / self.viewport.scale);
                    node.position = moved_position(origin, delta);
                }
                Cow::Owned(moved)
            }
            Gesture::Pan | Gesture::Wire { .. } => Cow::Borrowed(definition),
        };
        if self.definition.as_ref() != Some(shown.as_ref()) {
            self.scene = flow_scene(&shown);
            self.definition = Some(shown.into_owned());
        }
        self.viewport.size = size;
        let measured = size.0 > 0.0 && size.1 > 0.0;
        if measured && self.scene.bounds.is_some() && self.fitted_flow.as_deref() != Some(flow_id) {
            self.fitted_flow = Some(flow_id.to_owned());
            self.fit();
        }
    }

    pub fn fit(&mut self) {
        if let Some(bounds) = self.scene.bounds {
            self.viewport.fit_scaled(bounds, MINIMAP_FIT_RESERVE_PX, FLOW_FIT_MAX_SCALE);
        }
    }

    fn clamp(&mut self) {
        if let Some(bounds) = self.scene.bounds {
            self.viewport.clamp(bounds);
        }
    }

    pub fn wheel(&mut self, delta_y: f32) {
        self.viewport.pan_by(0.0, delta_y);
        self.clamp();
    }

    fn grab(&self, point: Point2) -> Gesture {
        let Some(definition) = &self.definition else {
            return Gesture::Pan;
        };
        let ports = flow_ports(definition, &self.scene, &self.viewport);
        if let Some(port) = port_at(&ports, point).and_then(|index| ports.get(index)) {
            return Gesture::Wire {
                slot: port.slot,
                outcome: port.outcome,
                anchor: self.viewport.to_world(port.start),
                at: point,
            };
        }
        match hit_test(&self.scene.nodes, self.viewport.to_world(point))
            .and_then(|slot| definition.nodes.get(slot).map(|node| (slot, node)))
        {
            Some((slot, node)) => {
                Gesture::Move { slot, origin: node.position.clone(), shift: (0.0, 0.0) }
            }
            None => Gesture::Pan,
        }
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
        self.gesture = self.grab(point);
    }

    pub fn drag_to(&mut self, point: Point2) {
        if let Some((dx, dy)) = self.interaction.drag_to(point) {
            match &mut self.gesture {
                Gesture::Pan => {
                    self.viewport.pan_by(dx, dy);
                    self.clamp();
                }
                Gesture::Move { shift, .. } => *shift = (shift.0 + dx, shift.1 + dy),
                Gesture::Wire { at, .. } => *at = point,
            }
        }
    }

    pub fn wire_preview(&self) -> Option<(Point2, Point2)> {
        match &self.gesture {
            Gesture::Wire { anchor, at, .. } => Some((self.viewport.to_screen(*anchor), *at)),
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
        let click = self.interaction.end();
        let gesture = std::mem::replace(&mut self.gesture, Gesture::Pan);
        if let Some(start) = click {
            return match hit_test(&self.scene.nodes, self.viewport.to_world(start))
                .and_then(|slot| self.scene.ids.get(slot).copied())
            {
                Some(index) => DragOutcome::Selected(index),
                None => DragOutcome::Idle,
            };
        }
        match gesture {
            Gesture::Pan => DragOutcome::Idle,
            Gesture::Move { slot, origin, shift } => {
                let delta = (shift.0 / self.viewport.scale, shift.1 / self.viewport.scale);
                DragOutcome::Moved { slot, position: moved_position(&origin, delta) }
            }
            Gesture::Wire { slot, outcome, at, .. } => {
                match hit_test(&self.scene.nodes, self.viewport.to_world(at)) {
                    Some(to) => DragOutcome::Connected { from: slot, outcome, to },
                    None => DragOutcome::Idle,
                }
            }
        }
    }

    pub fn jump_to(&mut self, world: Point2) {
        let half = (self.viewport.size.0 * 0.5, self.viewport.size.1 * 0.5);
        self.viewport.keep_under(half, world);
        self.clamp();
    }

    pub fn reveal(&mut self, node: usize) {
        if let Some(rect) = self.scene.rect_of(node).copied() {
            self.viewport.center_on(rect);
            self.clamp();
        }
    }
}
