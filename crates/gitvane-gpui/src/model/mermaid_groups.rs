use std::iter::successors;

use crate::model::mermaid_flowchart::{
    Axes, DiagramShape, Items, MermaidError, PlacedNode, below_limit,
};
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Group {
    id: String,
    title: String,
    parent: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Groups {
    list: Vec<Group>,
    open: Vec<usize>,
}

type Span = Option<(usize, usize)>;

impl Groups {
    pub(super) fn open(&mut self, id: &str, title: String) -> Result<(), MermaidError> {
        below_limit(self.list.len(), theme::DIAGRAM_MAX_GROUPS)?;
        let title = title.replace('\n', " ");
        self.list.push(Group { id: id.to_owned(), title, parent: self.current() });
        self.open.push(self.list.len() - 1);
        Ok(())
    }

    pub(super) fn close(&mut self) -> Result<(), MermaidError> {
        self.open.pop().map(drop).ok_or(MermaidError::Malformed)
    }

    pub(super) fn current(&self) -> Option<usize> {
        self.open.last().copied()
    }

    pub(super) fn adopt(&self, owner: Option<usize>) -> Option<usize> {
        owner.filter(|group| !self.open.contains(group)).or(self.current())
    }

    pub(super) fn count(&self) -> usize {
        self.list.len()
    }

    pub(super) fn id(&self, group: usize) -> &str {
        &self.list[group].id
    }

    pub(super) fn title(&self, group: usize) -> &str {
        &self.list[group].title
    }

    pub(super) fn retitle(&mut self, group: usize, title: &str) {
        self.list[group].title = title.replace('\n', " ");
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (usize, &str, &str)> {
        self.list
            .iter()
            .enumerate()
            .map(|(index, group)| (index, group.id.as_str(), group.title.as_str()))
    }

    fn chain(&self, owner: Option<usize>) -> impl Iterator<Item = usize> {
        successors(owner, move |group| self.list[*group].parent)
    }

    pub(super) fn holds(&self, group: usize, owner: Option<usize>) -> bool {
        self.chain(owner).any(|known| known == group)
    }

    pub(super) fn common(&self, a: Option<usize>, b: Option<usize>) -> Option<usize> {
        self.chain(a).find(|group| self.holds(*group, b))
    }

    fn children(&self, parent: Option<usize>) -> impl Iterator<Item = usize> {
        (0..self.list.len()).filter(move |group| self.list[*group].parent == parent)
    }

    fn spans(&self, nodes: impl Iterator<Item = (Option<usize>, usize)>) -> Vec<Span> {
        let mut spans: Vec<Span> = vec![None; self.list.len()];
        for (owner, level) in nodes {
            for group in self.chain(owner) {
                spans[group] = Some(match spans[group] {
                    Some((first, last)) => (first.min(level), last.max(level)),
                    None => (level, level),
                });
            }
        }
        spans
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub(super) low: Axes,
    pub(super) high: Axes,
}

impl Frame {
    fn holds(&self, at: Axes) -> bool {
        at.0 >= self.low.0 && at.0 <= self.high.0 && at.1 >= self.low.1 && at.1 <= self.high.1
    }

    pub(super) fn stop(&self, points: &mut Vec<Axes>) {
        let outside = |point: Option<&Axes>| point.is_some_and(|point| !self.holds(*point));
        if !outside(points.first()) || outside(points.last()) {
            return;
        }
        while points.len() > 2 && self.holds(points[points.len() - 2]) {
            points.pop();
        }
        let [.., outside, inside] = points.as_mut_slice() else { return };
        let entry = |from: f32, to: f32, low: f32, high: f32| {
            let edge = from.clamp(low, high);
            if edge == from { 0.0 } else { (edge - from) / (to - from) }
        };
        let along = entry(outside.0, inside.0, self.low.0, self.high.0).max(entry(
            outside.1,
            inside.1,
            self.low.1,
            self.high.1,
        ));
        *inside = (
            outside.0 + (inside.0 - outside.0) * along,
            outside.1 + (inside.1 - outside.1) * along,
        );
    }
}

struct Members {
    loose: Vec<usize>,
    grouped: Vec<Vec<usize>>,
    middle: Vec<f32>,
}

impl Members {
    fn new(groups: &Groups, items: &Items, center: &[f32]) -> Self {
        let mut loose = Vec::new();
        let mut grouped = vec![Vec::new(); groups.count()];
        let mut totals = vec![(0.0_f32, 0.0_f32); groups.count()];
        for (item, owner) in items.owner.iter().enumerate() {
            let Some(group) = *owner else {
                loose.push(item);
                continue;
            };
            grouped[group].push(item);
            totals[group].0 += center[item];
            totals[group].1 += 1.0;
        }
        for child in (0..totals.len()).rev() {
            if let Some(parent) = groups.list[child].parent {
                let (sum, count) = totals[child];
                totals[parent].0 += sum;
                totals[parent].1 += count;
            }
        }
        let middle = totals.iter().map(|(sum, count)| sum / count.max(1.0)).collect();
        Self { loose, grouped, middle }
    }

    fn of(&self, container: Option<usize>) -> &[usize] {
        match container {
            Some(group) => &self.grouped[group],
            None => &self.loose,
        }
    }
}

pub(super) struct GroupLayout<'a> {
    groups: &'a Groups,
    horizontal: bool,
    spans: Vec<Span>,
    titles: Vec<f32>,
    rooms: Vec<Axes>,
    cross: Vec<Axes>,
}

impl<'a> GroupLayout<'a> {
    pub(super) fn new(
        groups: &'a Groups,
        (horizontal, reversed): (bool, bool),
        nodes: impl Iterator<Item = (Option<usize>, usize)>,
    ) -> Self {
        let spans = groups.spans(nodes);
        let titled = theme::DIAGRAM_GROUP_PAD_PX + theme::DIAGRAM_LABEL_HEIGHT_PX;
        let own = match (horizontal, reversed) {
            (true, _) => (theme::DIAGRAM_GROUP_PAD_PX, theme::DIAGRAM_GROUP_PAD_PX),
            (false, false) => (titled, theme::DIAGRAM_GROUP_PAD_PX),
            (false, true) => (theme::DIAGRAM_GROUP_PAD_PX, titled),
        };
        let mut rooms = vec![own; spans.len()];
        for child in (0..spans.len()).rev() {
            let Some(parent) = groups.list[child].parent else { continue };
            let (Some(inner), Some(outer)) = (spans[child], spans[parent]) else { continue };
            if inner.0 == outer.0 {
                rooms[parent].0 = rooms[parent].0.max(own.0 + rooms[child].0);
            }
            if inner.1 == outer.1 {
                rooms[parent].1 = rooms[parent].1.max(own.1 + rooms[child].1);
            }
        }
        let cross = vec![(0.0, 0.0); spans.len()];
        let titles = groups
            .list
            .iter()
            .map(|group| {
                crate::model::label_size(&group.title).0 + theme::DIAGRAM_GROUP_PAD_PX * 2.0
            })
            .collect();
        Self { groups, horizontal, spans, titles, rooms, cross }
    }

    pub(super) fn level_room(&self, level: usize) -> Axes {
        let mut room: Axes = (0.0, 0.0);
        for (span, own) in self.spans.iter().zip(&self.rooms) {
            let Some((first, last)) = *span else { continue };
            if first == level {
                room.0 = room.0.max(own.0);
            }
            if last == level {
                room.1 = room.1.max(own.1);
            }
        }
        room
    }

    pub(super) fn level_extent(&self, level: usize) -> f32 {
        if !self.horizontal {
            return 0.0;
        }
        self.spans
            .iter()
            .zip(&self.titles)
            .filter_map(|(span, title)| {
                let (first, last) = (*span)?;
                let steps = (last - first) / theme::DIAGRAM_RANK_STEP + 1;
                (first..=last).contains(&level).then(|| title / steps as f32)
            })
            .fold(0.0, f32::max)
    }

    pub(super) fn arrange(&mut self, items: &Items, levels: usize, center: &mut [f32]) {
        let mut frontier = vec![f32::NEG_INFINITY; levels];
        let members = Members::new(self.groups, items, center);
        self.arrange_within(None, items, &members, &mut frontier, center);
    }

    fn arrange_within(
        &mut self,
        container: Option<usize>,
        items: &Items,
        members: &Members,
        frontier: &mut [f32],
        center: &mut [f32],
    ) {
        enum Unit {
            Item(usize),
            Group(usize, (usize, usize)),
        }
        let groups = self.groups;
        let mut units: Vec<(f32, Unit)> =
            members.of(container).iter().map(|&item| (center[item], Unit::Item(item))).collect();
        for group in groups.children(container) {
            let Some(span) = self.spans[group] else { continue };
            units.push((members.middle[group], Unit::Group(group, span)));
        }
        units.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (wanted, unit) in units {
            match unit {
                Unit::Item(item) => {
                    let half = items.cross[item] / 2.0;
                    let front = &mut frontier[items.rank[item]];
                    center[item] = wanted.max(*front + theme::DIAGRAM_NODE_GAP_PX + half);
                    *front = center[item] + half + items.extra[item];
                }
                Unit::Group(group, (first, last)) => {
                    let pad = theme::DIAGRAM_GROUP_PAD_PX;
                    let lead =
                        if self.horizontal { pad + theme::DIAGRAM_LABEL_HEIGHT_PX } else { pad };
                    let start =
                        frontier[first..=last].iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    frontier[first..=last].fill(start + lead);
                    self.arrange_within(Some(group), items, members, frontier, center);
                    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
                    for &item in members.of(Some(group)) {
                        let half = items.cross[item] / 2.0;
                        low = low.min(center[item] - half);
                        high = high.max(center[item] + half + items.extra[item]);
                    }
                    for child in groups.children(Some(group)).filter(|c| self.spans[*c].is_some()) {
                        low = low.min(self.cross[child].0);
                        high = high.max(self.cross[child].1);
                    }
                    low -= lead;
                    high += pad;
                    if !self.horizontal {
                        high = high.max(low + self.titles[group]);
                    }
                    self.cross[group] = (low, high);
                    frontier[first..=last].fill(high);
                }
            }
        }
    }

    pub(super) fn frames(&self, band: &[Axes]) -> Vec<Option<Frame>> {
        let placed = self.spans.iter().zip(&self.rooms).zip(&self.cross);
        placed
            .map(|((span, room), cross)| {
                let (first, last) = (*span)?;
                Some(Frame {
                    low: (band[first].0 - room.0, cross.0),
                    high: (band[last].1 + room.1, cross.1),
                })
            })
            .collect()
    }
}

pub(super) fn placed_group(title: &str, a: Axes, b: Axes) -> PlacedNode {
    PlacedNode {
        shape: DiagramShape::Group,
        ..PlacedNode::boxed(
            title.to_owned(),
            ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
            ((a.0 - b.0).abs(), (a.1 - b.1).abs()),
        )
    }
}

impl PlacedNode {
    pub(crate) fn title_origin(&self) -> crate::model::Vertex {
        let width = crate::model::label_size(&self.label).0;
        let left = self.center.0 - self.size.0 / 2.0 + theme::DIAGRAM_GROUP_PAD_PX;
        let right = self.center.0 + self.size.0 / 2.0 - theme::DIAGRAM_GROUP_PAD_PX - width;
        (if self.title_right { right.max(left) } else { left }, self.center.1 - self.size.1 / 2.0)
    }

    pub(super) fn avoid_title_crossings(
        &mut self,
        segments: impl Iterator<Item = (crate::model::Vertex, crate::model::Vertex)> + Clone,
    ) {
        let size = crate::model::label_size(&self.label);
        let mut collisions = |title_right| {
            self.title_right = title_right;
            let at = self.title_origin();
            let title = crate::model::Rect::new(at.0, at.1, size.0, size.1);
            segments
                .clone()
                .filter(|(a, b)| {
                    crate::model::Rect::new(
                        a.0.min(b.0),
                        a.1.min(b.1),
                        (a.0 - b.0).abs(),
                        (a.1 - b.1).abs(),
                    )
                    .inflated(crate::model::CORNER_RADIUS_PX + theme::CANVAS_EDGE_WIDTH_PX)
                    .intersects(&title)
                })
                .count()
        };
        let (left, right) = (collisions(false), collisions(true));
        self.title_right = right < left;
    }
}
