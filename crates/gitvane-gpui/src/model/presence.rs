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
    pointer: Option<PlanPoint>,
}

fn replaced<T: PartialEq>(held: &mut T, next: T) -> bool {
    let changed = *held != next;
    *held = next;
    changed
}

fn plan_point(graph: &MultiplanGraphView, (x, y): Point2) -> Option<PlanPoint> {
    let rects = &graph.scene().nodes;
    let slot = Anchor::at(rects, (x, y))?.node;
    let rect = rects.get(slot)?;
    let unit = PLAN_POINT_UNIT as f32;
    Some(PlanPoint {
        plan: graph.nodes().nth(slot)?.row.id.clone(),
        across: ((x - rect.x) / rect.width * unit).round() as i32,
        down: ((y - rect.y) / rect.height * unit).round() as i32,
    })
}

fn placed(graph: &MultiplanGraphView, point: &PlanPoint) -> Option<Point2> {
    let rect = graph.rect_of(&point.plan)?;
    let part = |offset: i32| offset as f32 / PLAN_POINT_UNIT as f32;
    Some((rect.x + part(point.across) * rect.width, rect.y + part(point.down) * rect.height))
}

impl CanvasPresence {
    pub fn set_peers(&mut self, peers: Vec<String>) -> bool {
        replaced(&mut self.peers, peers)
    }

    pub fn set_members(&mut self, members: Vec<PresentMember>) -> bool {
        replaced(&mut self.members, members)
    }

    pub fn point_at(&mut self, graph: Option<&MultiplanGraphView>, world: Option<Point2>) {
        self.pointer = graph.zip(world).and_then(|(graph, world)| plan_point(graph, world));
    }

    pub fn own(&self, selection: Option<&str>) -> PlanPresence {
        PlanPresence { cursor: self.pointer.clone(), selection: selection.map(str::to_owned) }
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
                selection: shown.selection.as_ref().and_then(|plan| graph.rect_of(plan)),
            })
            .collect()
    }
}
