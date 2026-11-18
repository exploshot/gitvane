use shared_types::flow::{FlowDefinition, FlowNode};

use super::edge_router::route_edges;
use super::node_canvas::{
    CanvasInteraction, MINIMAP_FIT_RESERVE_PX, Point2, Rect, Scene, SceneEdge, Viewport, hit_test,
    step_target,
};
use crate::copy;
use crate::theme;

fn slot_of(definition: &FlowDefinition, id: &str) -> Option<usize> {
    definition.nodes.iter().position(|node| node.id == id)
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
    let wired: Vec<(usize, usize, Option<&'static str>)> = definition
        .edges
        .iter()
        .filter_map(|edge| {
            Some((
                slot_of(definition, &edge.from)?,
                slot_of(definition, &edge.to)?,
                copy::flow_outcome_text(&edge.outcome),
            ))
        })
        .collect();
    let ends: Vec<(usize, usize)> = wired.iter().map(|(from, to, _)| (*from, *to)).collect();
    let edges = wired
        .into_iter()
        .map(|(from, to, label)| SceneEdge {
            from,
            to,
            dash: None,
            label: label.map(str::to_owned),
            trunk: false,
        })
        .collect();
    Scene::new(ids, nodes.clone(), edges, Vec::new()).with_routes(route_edges(&nodes, &ends))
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
}

impl Default for FlowCanvasSession {
    fn default() -> Self {
        Self {
            viewport: Viewport::new((0.0, 0.0)),
            interaction: CanvasInteraction::default(),
            fitted_flow: None,
            definition: None,
            scene: Scene::default(),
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
        if self.definition.as_ref() != Some(definition) {
            self.scene = flow_scene(definition);
            self.definition = Some(definition.clone());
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
            self.viewport.fit_scaled(bounds, MINIMAP_FIT_RESERVE_PX);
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

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
    }

    pub fn drag_to(&mut self, point: Point2) {
        if let Some((dx, dy)) = self.interaction.drag_to(point) {
            self.viewport.pan_by(dx, dy);
            self.clamp();
        }
    }

    pub fn end_drag(&mut self) -> Option<usize> {
        let click = self.interaction.end()?;
        let slot = hit_test(&self.scene.nodes, self.viewport.to_world(click))?;
        self.scene.ids.get(slot).copied()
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
