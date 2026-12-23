use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::theme;

pub const DRAG_THRESHOLD_PX: f32 = 4.0;
pub const FIT_PADDING_PX: f32 = 48.0;
pub const FIT_MIN_SCALE: f32 = 0.4;
pub const FLOW_FIT_MAX_SCALE: f32 = 1.5;
pub const MULTIPLAN_FIT_MAX_SCALE: f32 = 1.0;
pub const ZOOM_MAX_SCALE: f32 = 2.0;
pub const ZOOM_STEP_FACTOR: f32 = 1.25;
pub const CLAMP_VISIBLE_PX: f32 = 96.0;
pub const CULL_MARGIN_PX: f32 = 480.0;
pub const MINIMAP_WIDTH_PX: f32 = 200.0;
pub const MINIMAP_HEIGHT_PX: f32 = 140.0;
pub const MINIMAP_MARGIN_PX: f32 = 16.0;
pub const MINIMAP_MIN_MARK_PX: f32 = 3.0;
pub const MAX_DASH_SEGMENTS: f32 = 48.0;
const ZOOM_PERCENT: f32 = 100.0;
pub const UNIT_SCALE: f32 = 1.0;
const UNIT_SCALE_SNAP: f32 = 1e-4;

pub const HALF: f32 = 0.5;

pub type Point2 = (f32, f32);
pub type Dash = (f32, f32);
pub type CanvasBounds = Rc<Cell<Rect>>;

pub fn canvas_centre(bounds: &CanvasBounds) -> Point2 {
    let area = bounds.get();
    (area.width * HALF, area.height * HALF)
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn lerp(&self, to: &Rect, progress: f32) -> Rect {
        let mix = |from: f32, to: f32| from + (to - from) * progress;
        Rect::new(
            mix(self.x, to.x),
            mix(self.y, to.y),
            mix(self.width, to.width),
            mix(self.height, to.height),
        )
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center(&self) -> Point2 {
        (self.x + self.width * HALF, self.y + self.height * HALF)
    }

    pub fn contains(&self, (x, y): Point2) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }

    pub fn encloses(&self, other: &Rect) -> bool {
        self.contains((other.x, other.y)) && self.contains((other.right(), other.bottom()))
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect::new(x, y, self.right().max(other.right()) - x, self.bottom().max(other.bottom()) - y)
    }

    pub fn translated(&self, (dx, dy): Point2) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    pub fn inflated(&self, margin: f32) -> Rect {
        Rect::new(
            self.x - margin,
            self.y - margin,
            self.width + margin * 2.0,
            self.height + margin * 2.0,
        )
    }

    pub fn has_extent(&self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub pan: Point2,
    pub size: Point2,
    pub scale: f32,
}

impl Viewport {
    pub const fn new(size: Point2) -> Self {
        Self { pan: (0.0, 0.0), size, scale: 1.0 }
    }

    pub fn to_screen(&self, (x, y): Point2) -> Point2 {
        (x * self.scale + self.pan.0, y * self.scale + self.pan.1)
    }

    pub fn screen_rect(&self, rect: &Rect) -> Rect {
        let (x, y) = self.to_screen((rect.x, rect.y));
        Rect::new(x, y, rect.width * self.scale, rect.height * self.scale)
    }

    pub fn to_world(&self, (x, y): Point2) -> Point2 {
        ((x - self.pan.0) / self.scale, (y - self.pan.1) / self.scale)
    }

    pub fn zoom_percent(&self) -> u8 {
        (self.scale * ZOOM_PERCENT).round() as u8
    }

    pub fn visible_world(&self, margin: f32) -> Rect {
        let (x, y) = self.to_world((0.0, 0.0));
        Rect::new(x, y, self.size.0 / self.scale, self.size.1 / self.scale).inflated(margin)
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan = (self.pan.0 + dx, self.pan.1 + dy);
    }

    pub fn keep_under(&mut self, screen: Point2, world: Point2) {
        self.pan = (screen.0 - world.0 * self.scale, screen.1 - world.1 * self.scale);
    }

    pub fn zoom_at(&mut self, factor: f32, pointer: Point2, (min, max): Point2) {
        let scaled = (self.scale * factor).clamp(min, max);
        let scale = if (scaled - UNIT_SCALE).abs() < UNIT_SCALE_SNAP { UNIT_SCALE } else { scaled };
        self.zoom_to(scale, pointer, (min, max));
    }

    pub fn zoom_to(&mut self, scale: f32, pointer: Point2, (min, max): Point2) {
        let world = self.to_world(pointer);
        self.scale = scale.clamp(min, max);
        self.keep_under(pointer, world);
    }

    pub fn shows_all(&self, content: Rect) -> bool {
        self.visible_world(0.0).encloses(&content)
    }

    pub fn reveal(&mut self, target: Rect, minimap_shown: bool) {
        let obstacles: Vec<Rect> = minimap_shown
            .then(|| minimap_frame(self.size))
            .into_iter()
            .chain([fit_control_frame(self.size)])
            .collect();
        let shown = self.screen_rect(&target);
        let to_view = (
            axis_shift(shown.x, shown.right(), self.size.0),
            axis_shift(shown.y, shown.bottom(), self.size.1),
        );
        let placed = shown.translated(to_view);
        let view = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        let steps = obstacles.iter().flat_map(|o| {
            [
                (o.x - placed.right(), 0.0),
                (o.right() - placed.x, 0.0),
                (0.0, o.y - placed.bottom()),
                (0.0, o.bottom() - placed.y),
            ]
        });
        let clear = std::iter::once((0.0, 0.0))
            .chain(steps)
            .filter(|step| {
                let moved = placed.translated(*step);
                view.encloses(&moved) && !obstacles.iter().any(|o| moved.intersects(o))
            })
            .min_by(|a, b| (a.0.abs() + a.1.abs()).total_cmp(&(b.0.abs() + b.1.abs())));
        let (dx, dy) = clear.map_or(to_view, |step| (to_view.0 + step.0, to_view.1 + step.1));
        self.pan_by(dx, dy);
    }

    pub fn clamp(&mut self, content: Rect) {
        self.pan = (
            clamp_axis(self.pan.0, content.x * self.scale, content.width * self.scale, self.size.0),
            clamp_axis(
                self.pan.1,
                content.y * self.scale,
                content.height * self.scale,
                self.size.1,
            ),
        );
    }

    fn fit_content(&mut self, content: Rect, limits: Option<Point2>) {
        let centred = limits.is_some();
        if centred && !content.has_extent() {
            return;
        }
        let alignment = if centred { HALF } else { 0.0 };
        let available = (self.size.0 - FIT_PADDING_PX * 2.0, self.size.1 - FIT_PADDING_PX * 2.0);
        if let Some((min, max)) = limits {
            self.scale =
                (available.0 / content.width).min(available.1 / content.height).clamp(min, max);
        }
        self.pan = (
            FIT_PADDING_PX + (available.0 - content.width * self.scale).max(0.0) * alignment
                - content.x * self.scale,
            FIT_PADDING_PX + (available.1 - content.height * self.scale).max(0.0) * alignment
                - content.y * self.scale,
        );
    }

    pub fn fit(&mut self, content: Rect) {
        self.fit_content(content, None);
    }

    pub fn fit_scaled(&mut self, content: Rect, max_scale: f32) {
        self.fit_content(content, Some((FIT_MIN_SCALE, max_scale)));
    }

    pub fn fit_between(&mut self, content: Rect, (min, max): Point2) {
        self.fit_content(content, Some((min, max)));
        self.keep_under((self.size.0 * HALF, self.size.1 * HALF), content.center());
    }

    pub fn center_on(&mut self, target: Rect) {
        let (x, y) = target.center();
        self.keep_under((self.size.0 * HALF, self.size.1 * HALF), (x, y));
        if target.height * self.scale > self.size.1 {
            self.pan.1 = FIT_PADDING_PX - target.y * self.scale;
        }
    }
}

fn axis_shift(low: f32, high: f32, extent: f32) -> f32 {
    (extent - high).min(0.0).max(-low)
}

fn clamp_axis(pan: f32, origin: f32, extent: f32, viewport: f32) -> f32 {
    let upper = viewport - CLAMP_VISIBLE_PX - origin;
    let lower = CLAMP_VISIBLE_PX - (origin + extent);
    pan.min(upper).max(lower)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub node: usize,
    pub fraction: Point2,
}

impl Anchor {
    pub fn at(rects: &[Rect], world: Point2) -> Option<Self> {
        let node = hit_test(rects, world).or_else(|| nearest(rects, world))?;
        let rect = rects.get(node)?;
        Some(Self {
            node,
            fraction: (
                ((world.0 - rect.x) / rect.width).clamp(0.0, 1.0),
                ((world.1 - rect.y) / rect.height).clamp(0.0, 1.0),
            ),
        })
    }

    pub fn world_point(&self, rects: &[Rect]) -> Option<Point2> {
        let rect = rects.get(self.node)?;
        Some((rect.x + rect.width * self.fraction.0, rect.y + rect.height * self.fraction.1))
    }
}

fn distance_squared((ax, ay): Point2, (bx, by): Point2) -> f32 {
    (ax - bx).powi(2) + (ay - by).powi(2)
}

fn nearest(rects: &[Rect], world: Point2) -> Option<usize> {
    rects
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            distance_squared(a.center(), world).total_cmp(&distance_squared(b.center(), world))
        })
        .map(|(index, _)| index)
}

pub fn hit_test(rects: &[Rect], world: Point2) -> Option<usize> {
    rects.iter().rposition(|rect| rect.contains(world))
}

pub fn visible_indices(rects: &[Rect], viewport: &Viewport, margin: f32) -> Vec<usize> {
    let window = viewport.visible_world(margin);
    rects
        .iter()
        .enumerate()
        .filter(|(_, rect)| rect.intersects(&window))
        .map(|(index, _)| index)
        .collect()
}

pub fn step_target(order: &[usize], current: Option<usize>, delta: isize) -> Option<usize> {
    let position = current.and_then(|node| order.iter().position(|&candidate| candidate == node));
    let target = match position {
        Some(position) => position.checked_add_signed(delta)?,
        None if delta > 0 => 0,
        None => order.len().checked_sub(1)?,
    };
    order.get(target).copied()
}

pub fn route_bounds(route: &[Point2]) -> Option<Rect> {
    let (first, rest) = route.split_first()?;
    let (min, max) = rest.iter().fold((*first, *first), |(min, max), point| {
        ((min.0.min(point.0), min.1.min(point.1)), (max.0.max(point.0), max.1.max(point.1)))
    });
    Some(Rect::new(min.0, min.1, max.0 - min.0, max.1 - min.1))
}

pub fn dashed(from: Point2, to: Point2, pattern: Option<Dash>) -> Vec<(Point2, Point2)> {
    let Some((dash, gap)) = pattern else {
        return vec![(from, to)];
    };
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy);
    let period = (dash + gap).max(length / MAX_DASH_SEGMENTS);
    if length <= 0.0 || period <= 0.0 {
        return vec![(from, to)];
    }
    let dash_share = dash / (dash + gap);
    let count = (length / period).ceil() as usize;
    (0..count)
        .map(|index| {
            let start = index as f32 * period / length;
            let end = (start + period * dash_share / length).min(1.0);
            ((from.0 + dx * start, from.1 + dy * start), (from.0 + dx * end, from.1 + dy * end))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneEdge {
    pub from: usize,
    pub to: usize,
    pub dash: Option<Dash>,
    pub label: Option<String>,
    pub pinned: Option<Point2>,
    pub lit: bool,
    pub directed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneFrame {
    pub rect: Rect,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    pub ids: Vec<usize>,
    pub nodes: Vec<Rect>,
    pub edges: Vec<SceneEdge>,
    pub frames: Vec<SceneFrame>,
    pub bounds: Option<Rect>,
    routes: Vec<Option<Vec<Point2>>>,
    slots: HashMap<usize, usize>,
}

impl Scene {
    pub fn new(
        ids: Vec<usize>,
        nodes: Vec<Rect>,
        edges: Vec<SceneEdge>,
        frames: Vec<SceneFrame>,
    ) -> Self {
        let bounds = nodes
            .iter()
            .chain(frames.iter().map(|frame| &frame.rect))
            .copied()
            .reduce(|a, b| a.union(&b));
        let slots = ids.iter().enumerate().map(|(slot, id)| (*id, slot)).collect();
        Self { ids, nodes, edges, frames, bounds, routes: Vec::new(), slots }
    }

    pub fn with_routes(mut self, routes: Vec<Option<Vec<Point2>>>) -> Self {
        self.routes = routes;
        self
    }

    pub fn route(&self, edge: usize) -> Option<&[Point2]> {
        self.routes.get(edge)?.as_deref()
    }

    pub fn rect_of(&self, id: usize) -> Option<&Rect> {
        self.slots.get(&id).and_then(|slot| self.nodes.get(*slot))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Minimap {
    scale: f32,
    offset: Point2,
}

impl Minimap {
    pub fn new(content: Rect, size: Point2) -> Option<Self> {
        content.has_extent().then(|| {
            let scale = (size.0 / content.width).min(size.1 / content.height);
            Self {
                scale,
                offset: (
                    (size.0 - content.width * scale) * HALF - content.x * scale,
                    (size.1 - content.height * scale) * HALF - content.y * scale,
                ),
            }
        })
    }

    pub fn rect(&self, world: &Rect) -> Rect {
        Rect::new(
            world.x * self.scale + self.offset.0,
            world.y * self.scale + self.offset.1,
            world.width * self.scale,
            world.height * self.scale,
        )
    }

    pub fn to_world(&self, (x, y): Point2) -> Point2 {
        ((x - self.offset.0) / self.scale, (y - self.offset.1) / self.scale)
    }
}

fn fit_control_frame(canvas: Point2) -> Rect {
    let reach = theme::SPACE_16_PX + theme::ICON_SM_PX;
    let width = reach + theme::SPACE_8_PX * 2.0;
    Rect::new(canvas.0 - width, 0.0, width, reach + theme::SPACE_4_PX * 2.0)
}

pub fn minimap_frame(canvas: Point2) -> Rect {
    Rect::new(
        canvas.0 - MINIMAP_WIDTH_PX - MINIMAP_MARGIN_PX,
        canvas.1 - MINIMAP_HEIGHT_PX - MINIMAP_MARGIN_PX,
        MINIMAP_WIDTH_PX,
        MINIMAP_HEIGHT_PX,
    )
}

pub fn minimap_shown(viewport: &Viewport, scene: &Scene) -> bool {
    scene.bounds.is_some_and(|content| !viewport.shows_all(content))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    start: Point2,
    last: Point2,
    moved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardEdge {
    Right,
    Bottom,
    Corner,
}

impl CardEdge {
    fn grows(self, delta: Point2) -> Point2 {
        match self {
            Self::Right => (delta.0, 0.0),
            Self::Bottom => (0.0, delta.1),
            Self::Corner => delta,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Resize {
    unit: usize,
    edge: CardEdge,
    start: Point2,
    base: Point2,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CanvasInteraction {
    drag: Option<Drag>,
    resize: Option<Resize>,
}

impl CanvasInteraction {
    pub fn begin(&mut self, point: Point2) {
        self.drag = Some(Drag { start: point, last: point, moved: false });
    }

    pub fn begin_resize(&mut self, unit: usize, edge: CardEdge, start: Point2, base: Point2) {
        self.resize = Some(Resize { unit, edge, start, base });
    }

    pub fn resize_to(&self, point: Point2) -> Option<(usize, Point2)> {
        let resize = self.resize?;
        let (grow_x, grow_y) =
            resize.edge.grows((point.0 - resize.start.0, point.1 - resize.start.1));
        Some((resize.unit, (resize.base.0 + grow_x, resize.base.1 + grow_y)))
    }

    pub fn drag_to(&mut self, point: Point2) -> Option<Point2> {
        let drag = self.drag.as_mut()?;
        if !drag.moved && distance_squared(drag.start, point) < DRAG_THRESHOLD_PX.powi(2) {
            return None;
        }
        drag.moved = true;
        let delta = (point.0 - drag.last.0, point.1 - drag.last.1);
        drag.last = point;
        Some(delta)
    }

    pub fn end(&mut self) -> Option<Point2> {
        self.resize = None;
        let drag = self.drag.take()?;
        (!drag.moved).then_some(drag.start)
    }
}

#[derive(Debug, Clone)]
pub struct PanZoom {
    viewport: Viewport,
    interaction: CanvasInteraction,
    content: Option<Rect>,
    fitted: Option<String>,
    adjusted: bool,
    fit_max: f32,
}

impl PanZoom {
    pub fn with_fit_max(fit_max: f32) -> Self {
        Self {
            viewport: Viewport::new((0.0, 0.0)),
            interaction: CanvasInteraction::default(),
            content: None,
            fitted: None,
            adjusted: false,
            fit_max,
        }
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn settle(&mut self, id: &str, size: Point2, content: Option<Rect>) {
        self.viewport.size = size;
        self.content = content;
        let measured = size.0 > 0.0 && size.1 > 0.0;
        if measured && content.is_some() && self.fitted.as_deref() != Some(id) {
            self.fitted = Some(id.to_owned());
            self.fit();
        }
        self.clamp();
    }

    pub fn hold(&mut self, screen: Point2, world: Point2) {
        self.viewport.keep_under(screen, world);
    }

    pub fn refit_unless_adjusted(&mut self) {
        if !self.adjusted {
            self.fitted = None;
        }
    }

    pub fn fit(&mut self) {
        self.adjusted = false;
        if let Some(content) = self.content {
            self.viewport.fit_scaled(content, self.fit_max);
        }
    }

    pub fn frame(&mut self, target: Rect) {
        if !self.viewport.shows_all(target) {
            self.adjusted = true;
            self.viewport.fit_scaled(target, self.fit_max);
            self.clamp();
        }
    }

    fn clamp(&mut self) {
        if let Some(content) = self.content {
            self.viewport.clamp(content);
        }
    }

    pub fn wheel(&mut self, delta_x: f32, delta_y: f32) {
        self.adjusted = true;
        self.viewport.pan_by(delta_x, delta_y);
        self.clamp();
    }

    pub fn pinch(&mut self, delta: f32, pointer: Point2) {
        self.adjusted = true;
        self.viewport.zoom_at(UNIT_SCALE + delta, pointer, (FIT_MIN_SCALE, ZOOM_MAX_SCALE));
        self.clamp();
    }

    pub fn zoom_step(&mut self, direction: isize, pointer: Point2) {
        let factor = if direction > 0 { ZOOM_STEP_FACTOR } else { ZOOM_STEP_FACTOR.recip() };
        self.pinch(factor - UNIT_SCALE, pointer);
    }

    pub fn begin_drag(&mut self, point: Point2) {
        self.interaction.begin(point);
    }

    pub fn drag_to(&mut self, point: Point2, pan: bool) -> Option<Point2> {
        let (dx, dy) = self.interaction.drag_to(point)?;
        if pan {
            self.adjusted = true;
            self.viewport.pan_by(dx, dy);
            self.clamp();
        }
        Some((dx, dy))
    }

    pub fn end_drag(&mut self) -> Option<Point2> {
        self.interaction.end()
    }

    pub fn jump_to(&mut self, world: Point2) {
        self.adjusted = true;
        let half = (self.viewport.size.0 * HALF, self.viewport.size.1 * HALF);
        self.viewport.keep_under(half, world);
        self.clamp();
    }

    pub fn reveal(&mut self, target: Rect) {
        let minimap_shown = !self.content.is_some_and(|content| self.viewport.shows_all(content));
        self.viewport.reveal(target, minimap_shown);
        self.clamp();
    }
}
