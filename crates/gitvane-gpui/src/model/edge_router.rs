use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use super::node_canvas::{HALF, Point2, Rect};
use crate::theme;

pub const ROUTE_CLEARANCE_PX: f32 = 14.0;
const STACKED_GAP_PX: f32 = 2.0 * ROUTE_CLEARANCE_PX;
pub const CORNER_RADIUS_PX: f32 = 8.0;
const LANE_STEP_PX: f32 = 7.0;
const LANE_ATTEMPTS: [f32; 5] = [0.0, 1.0, -1.0, 2.0, -2.0];
const CORNER_STEPS: usize = 4;
const BEND_COST_PX: u32 = 48;
const HEADINGS: usize = 4;
const MERGE_EPSILON_PX: f32 = 0.5;
const LABEL_POSITIONS: [f32; 5] = [0.5, 0.35, 0.65, 0.2, 0.8];
const LABEL_LIFT_SIDES: [f32; 2] = [-1.0, 1.0];
const LABEL_AVOID_WIRES: [bool; 2] = [true, false];
const STEPS: [(i32, i32); HEADINGS] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn heading(self) -> usize {
        match self {
            Side::Right => 0,
            Side::Left => 1,
            Side::Bottom => 2,
            Side::Top => 3,
        }
    }

    fn horizontal(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    fn outward(self) -> (f32, f32) {
        match self {
            Side::Right => (1.0, 0.0),
            Side::Left => (-1.0, 0.0),
            Side::Bottom => (0.0, 1.0),
            Side::Top => (0.0, -1.0),
        }
    }

    fn port(self, rect: &Rect, fraction: f32) -> Point2 {
        match self {
            Side::Left => (rect.x, rect.y + rect.height * fraction),
            Side::Right => (rect.right(), rect.y + rect.height * fraction),
            Side::Top => (rect.x + rect.width * fraction, rect.y),
            Side::Bottom => (rect.x + rect.width * fraction, rect.bottom()),
        }
    }

    fn along(self, other: &Rect) -> f32 {
        let (x, y) = other.center();
        if self.horizontal() { y } else { x }
    }
}

fn sides(from: &Rect, to: &Rect) -> (Side, Side) {
    if to.x >= from.right() {
        (Side::Right, Side::Left)
    } else if to.right() <= from.x {
        (Side::Left, Side::Right)
    } else if to.y >= from.bottom() + STACKED_GAP_PX {
        (Side::Bottom, Side::Top)
    } else if to.bottom() <= from.y - STACKED_GAP_PX {
        (Side::Top, Side::Bottom)
    } else {
        (Side::Right, Side::Right)
    }
}

struct Plan<'a> {
    edge: usize,
    ends: (usize, usize),
    from: &'a Rect,
    to: &'a Rect,
    out: Side,
    into: Side,
}

type PortSlots = HashMap<(usize, Side), Vec<(f32, usize, bool)>>;

fn fractions(plans: &[Plan<'_>]) -> HashMap<(usize, bool), f32> {
    let mut groups: PortSlots = HashMap::new();
    for plan in plans {
        let (from, to) = plan.ends;
        groups.entry((from, plan.out)).or_default().push((
            plan.out.along(plan.to),
            plan.edge,
            true,
        ));
        groups.entry((to, plan.into)).or_default().push((
            plan.into.along(plan.from),
            plan.edge,
            false,
        ));
    }
    let mut assigned = HashMap::new();
    for entries in groups.values_mut() {
        entries.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let count = entries.len() as f32 + 1.0;
        for (position, (_, edge, start)) in entries.iter().enumerate() {
            assigned.insert((*edge, *start), (position as f32 + 1.0) / count);
        }
    }
    assigned
}

fn axis(values: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut stops: Vec<f32> = values.collect();
    stops.sort_by(f32::total_cmp);
    stops.dedup_by(|a, b| (*a - *b).abs() < MERGE_EPSILON_PX);
    let middles: Vec<f32> = stops.windows(2).map(|pair| (pair[0] + pair[1]) * HALF).collect();
    stops.extend(middles);
    stops.sort_by(f32::total_cmp);
    stops
}

fn nearest(stops: &[f32], value: f32) -> Option<usize> {
    stops
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - value).abs().total_cmp(&(b.1 - value).abs()))
        .map(|(index, _)| index)
}

fn blocked(obstacles: &[Rect], a: Point2, b: Point2) -> bool {
    obstacles.iter().any(|rect| {
        a.0.min(b.0) < rect.right()
            && a.0.max(b.0) > rect.x
            && a.1.min(b.1) < rect.bottom()
            && a.1.max(b.1) > rect.y
    })
}

fn relax(
    dist: &mut [u32],
    previous: &mut [usize],
    heap: &mut BinaryHeap<Reverse<(u32, usize)>>,
    from: usize,
    next: usize,
    cost: u32,
) {
    if let (Some(best), Some(link)) = (dist.get_mut(next), previous.get_mut(next))
        && cost < *best
    {
        *best = cost;
        *link = from;
        heap.push(Reverse((cost, next)));
    }
}

fn collinear(a: Point2, b: Point2, c: Point2) -> bool {
    (a.0 == b.0 && b.0 == c.0) || (a.1 == b.1 && b.1 == c.1)
}

pub(super) fn simplified(points: Vec<Point2>) -> Vec<Point2> {
    let mut kept: Vec<Point2> = Vec::with_capacity(points.len());
    for point in points {
        if kept.last() == Some(&point) {
            continue;
        }
        while let [.., a, b] = kept.as_slice()
            && collinear(*a, *b, point)
        {
            kept.pop();
        }
        kept.push(point);
    }
    kept
}

struct Waypoint {
    point: Point2,
    heading: usize,
}

fn search(obstacles: &[Rect], start: &Waypoint, goal: &Waypoint) -> Option<Vec<Point2>> {
    let xs = axis(
        obstacles
            .iter()
            .flat_map(|rect| [rect.x, rect.right()])
            .chain([start.point.0, goal.point.0]),
    );
    let ys = axis(
        obstacles
            .iter()
            .flat_map(|rect| [rect.y, rect.bottom()])
            .chain([start.point.1, goal.point.1]),
    );
    let width = xs.len();
    let state = |ix: usize, iy: usize, heading: usize| (iy * width + ix) * HEADINGS + heading;
    let begin = state(nearest(&xs, start.point.0)?, nearest(&ys, start.point.1)?, start.heading);
    let end = state(nearest(&xs, goal.point.0)?, nearest(&ys, goal.point.1)?, goal.heading);
    let total = width * ys.len() * HEADINGS;
    let mut dist = vec![u32::MAX; total];
    let mut previous = vec![usize::MAX; total];
    let mut heap = BinaryHeap::new();
    *dist.get_mut(begin)? = 0;
    heap.push(Reverse((0, begin)));
    while let Some(Reverse((cost, current))) = heap.pop() {
        if cost > dist.get(current).copied()? {
            continue;
        }
        if current == end {
            break;
        }
        let (cell, heading) = (current / HEADINGS, current % HEADINGS);
        let (ix, iy) = (cell % width, cell / width);
        let (dx, dy) = STEPS.get(heading).copied()?;
        let target = (ix.checked_add_signed(dx as isize), iy.checked_add_signed(dy as isize));
        if let (Some(nx), Some(ny)) = target
            && let (Some(&x), Some(&y), Some(&tx), Some(&ty)) =
                (xs.get(ix), ys.get(iy), xs.get(nx), ys.get(ny))
            && !blocked(obstacles, (x, y), (tx, ty))
        {
            let length = (tx - x).abs() + (ty - y).abs();
            relax(
                &mut dist,
                &mut previous,
                &mut heap,
                current,
                state(nx, ny, heading),
                cost + length.round() as u32,
            );
        }
        for turn in (0..HEADINGS).filter(|turn| *turn != heading) {
            let penalty = if turn ^ 1 == heading { BEND_COST_PX * 2 } else { BEND_COST_PX };
            relax(
                &mut dist,
                &mut previous,
                &mut heap,
                current,
                state(ix, iy, turn),
                cost + penalty,
            );
        }
    }
    if dist.get(end).copied()? == u32::MAX {
        return None;
    }
    let mut points = Vec::new();
    let mut cursor = end;
    while cursor != usize::MAX {
        let cell = cursor / HEADINGS;
        points.push((*xs.get(cell % width)?, *ys.get(cell / width)?));
        cursor = *previous.get(cursor)?;
    }
    points.reverse();
    Some(points)
}

fn obstacles_around(nodes: &[Rect], stubs: &[Point2]) -> Vec<Rect> {
    nodes
        .iter()
        .map(|rect| {
            let inflated = rect.inflated(ROUTE_CLEARANCE_PX);
            let swallows = stubs.iter().any(|stub| {
                stub.0 > inflated.x
                    && stub.0 < inflated.right()
                    && stub.1 > inflated.y
                    && stub.1 < inflated.bottom()
            });
            if swallows { *rect } else { inflated }
        })
        .collect()
}

fn route_plans(nodes: &[Rect], plans: &[Plan<'_>], count: usize) -> Vec<Option<Vec<Point2>>> {
    let slots = fractions(plans);
    let mut routes = vec![None; count];
    for plan in plans {
        let (Some(&leaving), Some(&arriving)) =
            (slots.get(&(plan.edge, true)), slots.get(&(plan.edge, false)))
        else {
            continue;
        };
        let exit = plan.out.port(plan.from, leaving);
        let entry = plan.into.port(plan.to, arriving);
        let (leave, arrive) = (plan.out.outward(), plan.into.outward());
        let first = (exit.0 + leave.0 * ROUTE_CLEARANCE_PX, exit.1 + leave.1 * ROUTE_CLEARANCE_PX);
        let last =
            (entry.0 + arrive.0 * ROUTE_CLEARANCE_PX, entry.1 + arrive.1 * ROUTE_CLEARANCE_PX);
        let obstacles = obstacles_around(nodes, &[first, last]);
        let inner = search(
            &obstacles,
            &Waypoint { point: first, heading: plan.out.heading() },
            &Waypoint { point: last, heading: plan.into.heading() ^ 1 },
        );
        let routed = inner.map(|inner| {
            let mut path = vec![exit];
            path.extend(inner);
            path.push(entry);
            simplified(path)
        });
        if let Some(slot) = routes.get_mut(plan.edge) {
            *slot = routed;
        }
    }
    routes
}

pub fn route_edges(nodes: &[Rect], edges: &[(usize, usize)]) -> Vec<Option<Vec<Point2>>> {
    let mut plans: Vec<Plan<'_>> = edges
        .iter()
        .enumerate()
        .filter_map(|(edge, (from_node, to_node))| {
            let (from_node, to_node) = (*from_node, *to_node);
            let (from, to) = (nodes.get(from_node)?, nodes.get(to_node)?);
            let (out, into) = sides(from, to);
            Some(Plan { edge, ends: (from_node, to_node), from, to, out, into })
        })
        .collect();
    let mut routes = route_plans(nodes, &plans, edges.len());
    let mut retried = false;
    for plan in plans
        .iter_mut()
        .filter(|plan| !plan.out.horizontal() && routes.get(plan.edge).is_some_and(Option::is_none))
    {
        (plan.out, plan.into) = (Side::Right, Side::Right);
        retried = true;
    }
    if retried {
        let second = route_plans(nodes, &plans, edges.len());
        routes = routes.into_iter().zip(second).map(|(first, retry)| first.or(retry)).collect();
    }
    separate_lanes(&mut routes, nodes);
    routes
}

#[derive(Clone, Copy)]
struct Lane {
    vertical: bool,
    coordinate: f32,
    low: f32,
    high: f32,
}

impl Lane {
    fn of(a: Point2, b: Point2) -> Self {
        if a.0 == b.0 {
            Self { vertical: true, coordinate: a.0, low: a.1.min(b.1), high: a.1.max(b.1) }
        } else {
            Self { vertical: false, coordinate: a.1, low: a.0.min(b.0), high: a.0.max(b.0) }
        }
    }

    fn cuts(&self, nodes: &[Rect], coordinate: f32) -> bool {
        let line = if self.vertical {
            Rect::new(coordinate, self.low, 0.0, self.high - self.low)
        } else {
            Rect::new(self.low, coordinate, self.high - self.low, 0.0)
        };
        nodes.iter().any(|node| node.inflated(MERGE_EPSILON_PX).intersects(&line))
    }

    fn crowds(&self, other: &Lane, coordinate: f32) -> bool {
        self.vertical == other.vertical
            && (other.coordinate - coordinate).abs() < LANE_STEP_PX * HALF
            && self.low < other.high
            && other.low < self.high
    }
}

fn separate_lanes(routes: &mut [Option<Vec<Point2>>], nodes: &[Rect]) {
    let mut taken: Vec<Lane> = Vec::new();
    for route in routes.iter_mut().flatten() {
        let last = route.len().saturating_sub(1);
        for index in 0..last {
            let (Some(&a), Some(&b)) = (route.get(index), route.get(index + 1)) else {
                continue;
            };
            let lane = Lane::of(a, b);
            let movable = index > 0 && index + 1 < last;
            let attempts = if movable { &LANE_ATTEMPTS[..] } else { &LANE_ATTEMPTS[..1] };
            let shift = attempts.iter().map(|step| step * LANE_STEP_PX).find(|shift| {
                !taken.iter().any(|other| lane.crowds(other, lane.coordinate + shift))
                    && !lane.cuts(nodes, lane.coordinate + shift)
            });
            let Some(shift) = shift else {
                taken.push(lane);
                continue;
            };
            if shift != 0.0 {
                for point in [index, index + 1] {
                    if let Some(vertex) = route.get_mut(point) {
                        if lane.vertical {
                            vertex.0 += shift;
                        } else {
                            vertex.1 += shift;
                        }
                    }
                }
            }
            taken.push(Lane { coordinate: lane.coordinate + shift, ..lane });
        }
    }
}

fn distance(a: Point2, b: Point2) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

fn toward(from: Point2, to: Point2, length: f32) -> Point2 {
    let span = distance(from, to);
    if span <= 0.0 {
        return from;
    }
    (from.0 + (to.0 - from.0) / span * length, from.1 + (to.1 - from.1) / span * length)
}

fn quadratic(a: Point2, control: Point2, b: Point2, t: f32) -> Point2 {
    let u = 1.0 - t;
    (
        u * u * a.0 + 2.0 * u * t * control.0 + t * t * b.0,
        u * u * a.1 + 2.0 * u * t * control.1 + t * t * b.1,
    )
}

pub fn rounded_polyline(points: &[Point2], radius: f32) -> Vec<Point2> {
    let mut rounded = Vec::new();
    for (index, point) in points.iter().enumerate() {
        let before = index.checked_sub(1).and_then(|previous| points.get(previous));
        match before.zip(points.get(index + 1)) {
            None => rounded.push(*point),
            Some((before, after)) => {
                let reach = radius
                    .min(distance(*before, *point) * HALF)
                    .min(distance(*point, *after) * HALF);
                let entry = toward(*point, *before, reach);
                let exit = toward(*point, *after, reach);
                rounded.extend(
                    (0..=CORNER_STEPS).map(|step| {
                        quadratic(entry, *point, exit, step as f32 / CORNER_STEPS as f32)
                    }),
                );
            }
        }
    }
    rounded
}

pub fn arrow_bounds(route: &[Point2], length: f32, half_width: f32) -> Option<Rect> {
    let [.., tail, tip] = route else {
        return None;
    };
    let base = toward(*tip, *tail, length);
    Some(
        Rect::new(
            tip.0.min(base.0),
            tip.1.min(base.1),
            (tip.0 - base.0).abs(),
            (tip.1 - base.1).abs(),
        )
        .inflated(half_width),
    )
}

pub struct EdgeLabels<'a> {
    pub obstacles: &'a [Rect],
    pub strict: bool,
}

pub(super) fn wire_spans(route: &[Point2]) -> impl Iterator<Item = Rect> + '_ {
    route.windows(2).filter_map(|pair| match pair {
        [a, b] => Some(Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())),
        _ => None,
    })
}

pub(super) fn settle<'a>(
    obstacles: impl Iterator<Item = &'a Rect>,
    from: Rect,
    gap: f32,
    down: bool,
) -> Rect {
    let mut order: Vec<&Rect> = obstacles.collect();
    if down {
        order.sort_by(|a, b| a.bottom().total_cmp(&b.bottom()));
    } else {
        order.sort_by(|a, b| b.y.total_cmp(&a.y));
    }
    order.into_iter().fold(from, |rect, other| match other.intersects(&rect) {
        true if down => Rect { y: other.bottom() + gap, ..rect },
        true => Rect { y: other.y - gap - rect.height, ..rect },
        false => rect,
    })
}

fn label_candidates(route: &[Point2], size: Point2, gap: f32, strict: bool) -> Vec<Point2> {
    let mut spans: Vec<(Point2, Point2)> = route
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] if distance(*a, *b) > 0.0 => Some((*a, *b)),
            _ => None,
        })
        .collect();
    spans.sort_by(|a, b| distance(b.0, b.1).total_cmp(&distance(a.0, a.1)));
    let along = spans.iter().flat_map(|(a, b)| {
        LABEL_POSITIONS.iter().map(move |t| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t))
    });
    let lifted = spans.iter().filter(|_| strict).flat_map(move |(a, b)| {
        let middle = ((a.0 + b.0) * HALF, (a.1 + b.1) * HALF);
        let normal =
            if a.1 == b.1 { (0.0, size.1 * HALF + gap) } else { (size.0 * HALF + gap, 0.0) };
        LABEL_LIFT_SIDES.map(|side| (middle.0 + side * normal.0, middle.1 + side * normal.1))
    });
    along.chain(lifted).collect()
}

pub fn place_labels(
    routes: &[(&[Point2], f32, bool)],
    obstacles: &[Rect],
    cards: &[Rect],
    arrows: &[Rect],
    height: f32,
    strict: bool,
) -> Vec<Option<Point2>> {
    let gap = if strict { theme::SPACE_4_PX } else { 0.0 };
    let wires: Vec<(usize, Rect)> = routes
        .iter()
        .enumerate()
        .filter(|_| strict)
        .flat_map(|(index, (route, _, _))| wire_spans(route).map(move |wire| (index, wire)))
        .collect();
    let mut ranked: Vec<_> = routes.iter().enumerate().collect();
    ranked.sort_by_key(|(_, (_, _, primary))| !primary);
    let mut placed: Vec<Rect> = Vec::new();
    let mut chosen: Vec<(usize, Option<Point2>)> = ranked
        .into_iter()
        .map(|(index, (route, width, _))| {
            let pill = |at: Point2, gap: f32| {
                Rect::new(at.0 - width * HALF, at.1 - height * HALF, *width, height).inflated(gap)
            };
            let crossed = wires.iter().filter(|(owner, _)| *owner != index).map(|(_, wire)| wire);
            let candidates = label_candidates(route, (*width, height), gap, strict);
            let hard = || obstacles.iter().chain(placed.iter()).chain(arrows);
            let free = |blockers: &[&[Rect]]| {
                candidates.iter().copied().find(|at| {
                    let rect = pill(*at, 0.0);
                    !blockers.iter().copied().flatten().any(|other| other.intersects(&rect))
                })
            };
            let at = LABEL_AVOID_WIRES
                .iter()
                .filter(|avoid| **avoid || strict)
                .find_map(|avoid| {
                    candidates.iter().copied().find(|at| {
                        let rect = pill(*at, gap);
                        !hard()
                            .chain(crossed.clone().filter(|_| *avoid))
                            .any(|other| other.intersects(&rect))
                    })
                })
                .or_else(|| {
                    free(&[obstacles, &placed, arrows])
                        .or_else(|| free(&[cards, &placed]))
                        .filter(|_| strict)
                });
            if let Some(at) = at {
                placed.push(pill(at, gap));
            }
            (index, at)
        })
        .collect();
    chosen.sort_by_key(|(index, _)| *index);
    chosen.into_iter().map(|(_, at)| at).collect()
}
