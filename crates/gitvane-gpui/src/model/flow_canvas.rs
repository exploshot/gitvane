use shared_types::flow::FlowDefinition;

use super::node_canvas::{
    CanvasInteraction, Point2, Rect, Scene, SceneEdge, Viewport, hit_test, step_target,
};
use crate::copy;

pub const FLOW_NODE_WIDTH_PX: f32 = 200.0;
pub const FLOW_NODE_HEIGHT_PX: f32 = 76.0;

fn slot_of(definition: &FlowDefinition, id: &str) -> Option<usize> {
    definition.nodes.iter().position(|node| node.id == id)
}

pub fn flow_scene(definition: &FlowDefinition) -> Scene {
    let ids = (0..definition.nodes.len()).collect();
    let nodes = definition
        .nodes
        .iter()
        .map(|node| {
            Rect::new(
                node.position.x as f32,
                node.position.y as f32,
                FLOW_NODE_WIDTH_PX,
                FLOW_NODE_HEIGHT_PX,
            )
        })
        .collect();
    let edges = definition
        .edges
        .iter()
        .filter_map(|edge| {
            Some(SceneEdge {
                from: slot_of(definition, &edge.from)?,
                to: slot_of(definition, &edge.to)?,
                dash: None,
                label: copy::flow_outcome_text(&edge.outcome),
                elbow: false,
            })
        })
        .collect();
    Scene::new(ids, nodes, edges, Vec::new())
}

pub fn step_node(count: usize, current: Option<usize>, delta: isize) -> Option<usize> {
    let order: Vec<usize> = (0..count).collect();
    step_target(&order, current, delta)
}

pub struct FlowCanvasSession {
    viewport: Viewport,
    interaction: CanvasInteraction,
    fitted_flow: Option<String>,
}

impl Default for FlowCanvasSession {
    fn default() -> Self {
        Self {
            viewport: Viewport::new((0.0, 0.0)),
            interaction: CanvasInteraction::default(),
            fitted_flow: None,
        }
    }
}

impl FlowCanvasSession {
    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn settle(&mut self, flow_id: &str, size: Point2, scene: &Scene) {
        self.viewport.size = size;
        let measured = size.0 > 0.0 && size.1 > 0.0;
        if measured && scene.bounds.is_some() && self.fitted_flow.as_deref() != Some(flow_id) {
            self.fitted_flow = Some(flow_id.to_owned());
            self.fit(scene);
        }
    }

    pub fn fit(&mut self, scene: &Scene) {
        if let Some(bounds) = scene.bounds {
            self.viewport.fit(bounds);
        }
    }

    fn clamp(&mut self, scene: &Scene) {
        if let Some(bounds) = scene.bounds {
            self.viewport.clamp(bounds);
        }
    }

    pub fn wheel(&mut self, delta_y: f32, scene: &Scene) {
        self.viewport.pan_by(0.0, delta_y);
        self.clamp(scene);
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
    }

    pub fn drag_to(&mut self, point: Point2, scene: &Scene) {
        if let Some((dx, dy)) = self.interaction.drag_to(point) {
            self.viewport.pan_by(dx, dy);
            self.clamp(scene);
        }
    }

    pub fn end_drag(&mut self, scene: &Scene) -> Option<usize> {
        let click = self.interaction.end()?;
        let slot = hit_test(&scene.nodes, self.viewport.to_world(click))?;
        scene.ids.get(slot).copied()
    }

    pub fn jump_to(&mut self, world: Point2, scene: &Scene) {
        let half = (self.viewport.size.0 * 0.5, self.viewport.size.1 * 0.5);
        self.viewport.keep_under(half, world);
        self.clamp(scene);
    }

    pub fn reveal(&mut self, node: usize, scene: &Scene) {
        if let Some(rect) = scene.rect_of(node).copied() {
            self.viewport.center_on(rect);
            self.clamp(scene);
        }
    }
}
