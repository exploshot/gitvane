use workspace_runtime::space_presence::{PLAN_POINT_UNIT, PlanPoint, PlanPresence, PresentMember};

use super::multiplan::{MultiplanGraphView, author_name};
use super::node_canvas::{Anchor, Point2, Rect};
use crate::copy;

#[derive(Debug, Clone, PartialEq)]
pub struct PresenceMark {
    pub id: String,
    pub name: String,
    pub tone: usize,
    pub cursor: Option<Point2>,
    pub selection: Option<Rect>,
}

#[derive(Debug, Clone, Default)]
pub struct CanvasPresence {
    peers: Vec<String>,
    members: Vec<PresentMember>,
    pointer: Option<Point2>,
    unanswered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenceChange {
    Unchanged,
    Moved,
    Listed,
}

fn replaced<T: PartialEq>(held: &mut T, next: T) -> bool {
    let changed = *held != next;
    *held = next;
    changed
}

fn plan_point(graph: &MultiplanGraphView, (x, y): Point2) -> Option<PlanPoint> {
    let slot = Anchor::at(&graph.scene().nodes, (x, y))?.node;
    let (plan, rect) = graph.plans().nth(slot)?;
    let unit = PLAN_POINT_UNIT as f32;
    Some(PlanPoint {
        plan: plan.to_owned(),
        across: ((x - rect.x) / rect.width * unit).round() as i32,
        down: ((y - rect.y) / rect.height * unit).round() as i32,
    })
}

fn rect_of(graph: &MultiplanGraphView, plan: &str) -> Option<Rect> {
    graph.plans().find(|(id, _)| *id == plan).map(|(_, rect)| *rect)
}

fn placed(graph: &MultiplanGraphView, point: &PlanPoint) -> Option<Point2> {
    let rect = rect_of(graph, &point.plan)?;
    let part = |offset: i32| offset as f32 / PLAN_POINT_UNIT as f32;
    Some((rect.x + part(point.across) * rect.width, rect.y + part(point.down) * rect.height))
}

impl CanvasPresence {
    pub fn set_peers(&mut self, peers: Vec<String>) -> bool {
        replaced(&mut self.peers, peers)
    }

    pub fn set_members(&mut self, members: Vec<PresentMember>) -> PresenceChange {
        let listed = (self.names(), self.typing_line());
        if !replaced(&mut self.members, members) {
            PresenceChange::Unchanged
        } else if listed == (self.names(), self.typing_line()) {
            PresenceChange::Moved
        } else {
            PresenceChange::Listed
        }
    }

    pub fn set_unanswered(&mut self, unanswered: bool) -> bool {
        replaced(&mut self.unanswered, unanswered)
    }

    pub fn unanswered(&self) -> bool {
        self.unanswered
    }

    pub fn occupied(&self) -> bool {
        !self.members.is_empty()
    }

    pub fn point_at(&mut self, window: Option<Point2>) {
        self.pointer = window;
    }

    pub fn pointer_within(&self, canvas: &Rect) -> Option<Point2> {
        let (x, y) = self.pointer?;
        let (x, y) = (x - canvas.x, y - canvas.y);
        let inside = (0.0..=canvas.width).contains(&x) && (0.0..=canvas.height).contains(&y);
        inside.then_some((x, y))
    }

    pub fn own(
        &self,
        graph: Option<&MultiplanGraphView>,
        world: Option<Point2>,
        selection: Option<&str>,
    ) -> PlanPresence {
        let cursor = graph.zip(world).and_then(|(graph, world)| plan_point(graph, world));
        PlanPresence { cursor, selection: selection.map(str::to_owned) }
    }

    pub fn names(&self) -> Vec<String> {
        let live = self.members.iter().map(|member| author_name(&member.author));
        let known =
            |peer: &str| self.members.iter().any(|live| live.author.device_id.starts_with(peer));
        live.chain(self.peers.iter().filter(|peer| !known(peer.as_str())).cloned()).collect()
    }

    pub fn typing_line(&self) -> Option<String> {
        let typing = self.members.iter().filter(|member| member.typing);
        let names: Vec<String> = typing.map(|member| author_name(&member.author)).collect();
        (!names.is_empty()).then(|| copy::multiplan_typing(&names))
    }

    pub fn marks(&self, graph: &MultiplanGraphView) -> Vec<PresenceMark> {
        self.members
            .iter()
            .map(|PresentMember { author, shown, .. }| PresenceMark {
                id: author.device_id.clone(),
                name: author_name(author),
                tone: author.device_id.bytes().map(usize::from).sum(),
                cursor: shown.cursor.as_ref().and_then(|point| placed(graph, point)),
                selection: shown.selection.as_ref().and_then(|plan| rect_of(graph, plan)),
            })
            .collect()
    }
}
