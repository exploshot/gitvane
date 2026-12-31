use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, BorderStyle, Bounds, Div, FocusHandle, Hsla, MouseButton, Pixels, SharedString,
    TouchPhase, canvas, div, fill, outline, point, px, rgb, size,
};

use crate::atoms::{
    ActionHandler, EdgeTone, IconName, RangeAction, TooltipExt, action_click, control_button,
    edge_layer, meta_text, press, pressable, secondary_button, skeleton_line,
};
use crate::copy;
use crate::element_ids::{
    KEY_BACKSPACE, KEY_DELETE, KEY_EQUALS, KEY_LEFT, KEY_MINUS, KEY_PLUS, KEY_RIGHT, KEY_ZERO,
    NODE_CANVAS_ANALYSE_ID, NODE_CANVAS_FIT_ID, NODE_CANVAS_FIT_WIDTH_ID,
    NODE_CANVAS_STATE_SELECTOR, NODE_CANVAS_ZOOM_IN_ID, NODE_CANVAS_ZOOM_OUT_ID,
    NODE_CANVAS_ZOOM_RESET_ID,
};
use crate::model::{
    AnalysisState, CORNER_RADIUS_PX, CULL_MARGIN_PX, CanvasBounds, CardEdge, CardHunk,
    ConstellationSession, DetailLevel, EdgeLabels, FRAME_HEADER_PX, HALF, MINIMAP_MIN_MARK_PX,
    Minimap, PanZoom, Point2, RangeGesture, Rect, Scene, SceneEdge, UNIT_SCALE, Viewport,
    arrow_bounds, canvas_centre, dashed, minimap_frame, place_labels, rounded_polyline,
    route_bounds, visible_indices,
};
use crate::molecules::{TicketLinks, empty_state};
use crate::organisms::{
    CardActions, CardFold, CardReview, ConstellationCard, ResizeBegin, ThreadAction, ThreadIntent,
    constellation_card,
};
use crate::theme::{self, ThemeStyle};
use review_analysis::WalkUnit;

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasAction {
    Wheel { delta_x: f32, delta_y: f32 },
    Pinch { delta: f32, at: Point2, phase: Option<TouchPhase> },
    Zoom { direction: isize, at: Point2 },
    DragBegin(Point2),
    DragMove(Point2),
    DragEnd,
    Jump(Point2),
    Fit,
    FitWidth,
    Analyse,
    OpenRepository,
    Step(isize),
    ToggleFold(usize),
    ToggleHunk(usize),
    ToggleReviewed(usize),
    ToggleReviewedFold(usize),
    RevealNotes(usize),
    Thread(ThreadIntent),
    Range(RangeGesture),
    Resize { unit: usize, edge: CardEdge, at: Point2 },
    ResetSize(usize),
    OpenFile(usize),
    OpenUse { unit: usize, name: Option<String> },
    Delete,
}

pub type CanvasHandler = ActionHandler<CanvasAction>;

pub fn pan_zoom_action(canvas: &mut PanZoom, action: CanvasAction) -> Option<CanvasAction> {
    match action {
        CanvasAction::Wheel { delta_x, delta_y } => canvas.wheel(delta_x, delta_y),
        CanvasAction::Pinch { delta, at, .. } => canvas.pinch(delta, at),
        CanvasAction::Zoom { direction, at } => canvas.zoom_step(direction, at),
        CanvasAction::DragBegin(point) => canvas.begin_drag(point),
        CanvasAction::DragMove(point) => {
            canvas.drag_to(point, true);
        }
        CanvasAction::Jump(world) => canvas.jump_to(world),
        CanvasAction::Fit => canvas.fit(),
        other => return Some(other),
    }
    None
}

pub type HunkSource<'a> = &'a dyn Fn(usize) -> Option<&'a CardHunk>;

pub type ReviewSource<'a> = &'a dyn Fn(&WalkUnit) -> CardReview;

pub struct NodeCanvas<'a> {
    pub session: &'a ConstellationSession,
    pub bounds: &'a CanvasBounds,
    pub focus: &'a FocusHandle,
    pub hunks: HunkSource<'a>,
    pub review: ReviewSource<'a>,
    pub commenting: bool,
    pub tickets: Option<TicketLinks<'a>>,
}

pub(super) fn local(bounds: &CanvasBounds, position: gpui::Point<Pixels>) -> Point2 {
    let origin = bounds.get();
    (f32::from(position.x) - origin.x, f32::from(position.y) - origin.y)
}

fn placed(origin: Bounds<Pixels>, rect: &Rect) -> Bounds<Pixels> {
    Bounds::new(
        point(origin.origin.x + px(rect.x), origin.origin.y + px(rect.y)),
        size(px(rect.width), px(rect.height)),
    )
}

pub(super) fn measure_layer(bounds: &CanvasBounds) -> impl IntoElement + use<> {
    let cell = bounds.clone();
    canvas(
        |area, _, _| area,
        move |_, area, window, _| {
            let next = Rect::new(
                f32::from(area.origin.x),
                f32::from(area.origin.y),
                f32::from(area.size.width),
                f32::from(area.size.height),
            );
            if cell.get() != next {
                cell.set(next);
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .size_full()
}

fn label_width(label: &str) -> f32 {
    label.chars().count() as f32 * theme::CANVAS_LABEL_CHAR_PX + 2.0 * theme::SPACE_4_PX
}

fn edge_label(label: &str, width: f32, at: Point2) -> Div {
    let palette = theme::palette();
    div()
        .absolute()
        .left(px(at.0))
        .top(px(at.1))
        .w_0()
        .h_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex_none()
                .min_w(px(width))
                .whitespace_nowrap()
                .px(px(theme::SPACE_4_PX))
                .radius_sm()
                .bg(rgb(palette.surface))
                .text_size(px(theme::sized(theme::TEXT_10_PX)))
                .text_color(rgb(palette.text_muted))
                .child(SharedString::from(label.to_owned())),
        )
}

fn lane(rect: &Rect) -> Div {
    let palette = theme::palette();
    div()
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .h(px(rect.height))
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_sunken))
}

fn frame_title(title: &str, rect: &Rect, inset: f32) -> Div {
    div()
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .px(px(inset))
        .h(px(FRAME_HEADER_PX))
        .flex()
        .items_center()
        .truncate()
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(theme::palette().text_secondary))
        .child(SharedString::from(title.to_owned()))
}

fn minimap_layer(
    viewport: &Viewport,
    scene: &Scene,
    canvas_size: Point2,
    on_action: &CanvasHandler,
    bounds: &CanvasBounds,
) -> Option<Div> {
    let content = scene.bounds?;
    let visible = viewport.visible_world(0.0);
    if visible.encloses(&content) {
        return None;
    }
    let frame = minimap_frame(canvas_size);
    let map = Minimap::new(content, (frame.width, frame.height))?;
    let clamped = |world: &Rect| {
        let screen = map.rect(world);
        Rect::new(
            screen.x,
            screen.y,
            screen.width.max(MINIMAP_MIN_MARK_PX),
            screen.height.max(MINIMAP_MIN_MARK_PX),
        )
    };
    let lanes: Vec<Rect> = scene.frames.iter().map(|lane| map.rect(&lane.rect)).collect();
    let nodes: Vec<Rect> = scene.nodes.iter().map(clamped).collect();
    let view = clamped(&visible);
    let palette = theme::palette();
    let handler = on_action.clone();
    let cell = bounds.clone();
    let surface = canvas(
        |area, _, _| area,
        move |_, area, window, _| {
            window.paint_quad(fill(area, Hsla::from(rgb(palette.surface_raised))));
            let lane_color =
                Hsla::from(rgb(palette.border)).opacity(theme::CANVAS_MINIMAP_LANE_OPACITY);
            for lane in &lanes {
                window.paint_quad(fill(placed(area, lane), lane_color));
            }
            let node_color =
                Hsla::from(rgb(palette.text_faint)).opacity(theme::CANVAS_MINIMAP_NODE_OPACITY);
            for node in &nodes {
                window.paint_quad(fill(placed(area, node), node_color));
            }
            window.paint_quad(outline(
                placed(area, &view),
                rgb(palette.accent),
                BorderStyle::Solid,
            ));
        },
    )
    .size_full();
    Some(
        div()
            .absolute()
            .left(px(frame.x))
            .top(px(frame.y))
            .w(px(frame.width))
            .h(px(frame.height))
            .overflow_hidden()
            .rounded(px(theme::RADIUS_MD_PX))
            .border_1()
            .border_color(rgb(palette.border))
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                let at = local(&cell, event.position);
                handler(CanvasAction::Jump(map.to_world((at.0 - frame.x, at.1 - frame.y))), cx);
                cx.stop_propagation();
            })
            .child(surface),
    )
}

fn fit_control(
    viewport: &Viewport,
    zoom_percent: u8,
    bounds: &CanvasBounds,
    focus: LayerFocus<'_>,
    on_action: &CanvasHandler,
) -> Div {
    let at = canvas_centre(bounds);
    let zoom = |id: &'static str, glyph, tooltip: &'static str, direction| {
        let action = CanvasAction::Zoom { direction, at };
        control_button(id, glyph, None, tooltip.into(), press(action_click(on_action, action)))
            .debug_selector(move || id.to_owned())
    };
    let label = div()
        .min_w(px(theme::CANVAS_ZOOM_LABEL_WIDTH_PX))
        .flex()
        .items_center()
        .justify_center()
        .child(meta_text(copy::percent_label(zoom_percent)));
    let percent = if focus.reset_zoom {
        let reset =
            CanvasAction::Pinch { delta: viewport.scale.recip() - UNIT_SCALE, at, phase: None };
        pressable(label, NODE_CANVAS_ZOOM_RESET_ID, press(action_click(on_action, reset)))
            .hint(copy::CANVAS_ZOOM_RESET)
            .into_any_element()
    } else {
        label.into_any_element()
    };
    let width = focus.fit_width.then(|| {
        control_button(
            NODE_CANVAS_FIT_WIDTH_ID,
            IconName::ScanSearch,
            Some(copy::CONSTELLATION_FIT_WIDTH.into()),
            copy::CONSTELLATION_FIT_WIDTH_HINT.into(),
            press(action_click(on_action, CanvasAction::FitWidth)),
        )
        .debug_selector(|| NODE_CANVAS_FIT_WIDTH_ID.to_owned())
    });
    div()
        .absolute()
        .top(px(theme::SPACE_16_PX))
        .right(px(theme::SPACE_16_PX))
        .flex()
        .gap(px(theme::SPACE_8_PX))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(zoom(
            NODE_CANVAS_ZOOM_OUT_ID,
            IconName::Minus,
            copy::SHORTCUT_ZOOM_OUT_LABEL.as_str(),
            -1,
        ))
        .child(percent)
        .child(zoom(
            NODE_CANVAS_ZOOM_IN_ID,
            IconName::Plus,
            copy::SHORTCUT_ZOOM_IN_LABEL.as_str(),
            1,
        ))
        .children(width)
        .child(
            control_button(
                NODE_CANVAS_FIT_ID,
                IconName::Maximize2,
                None,
                copy::CONSTELLATION_FIT.into(),
                press(action_click(on_action, CanvasAction::Fit)),
            )
            .debug_selector(|| NODE_CANVAS_FIT_ID.to_owned()),
        )
}

fn content(props: &NodeCanvas<'_>, scene: &Scene, on_action: &CanvasHandler) -> Div {
    let session = props.session;
    let viewport = session.viewport();
    let level = session.level();
    let pan = viewport.pan;
    let visible = visible_indices(&scene.nodes, viewport, CULL_MARGIN_PX);
    let constellation = session.constellation();
    let cards: Vec<AnyElement> = visible
        .iter()
        .filter_map(|slot| {
            let unit = *scene.ids.get(*slot)?;
            let node = constellation?.nodes().get(unit)?;
            let rect = scene.nodes.get(*slot)?.translated(pan);
            let fold = constellation?.fold_of(unit).map(|view| CardFold {
                view,
                on_toggle: card_action(on_action, CanvasAction::ToggleFold(unit)),
            });
            let range = props.commenting.then(|| {
                let handler = on_action.clone();
                let range: RangeAction =
                    Rc::new(move |gesture, cx| handler(CanvasAction::Range(gesture), cx));
                range
            });
            let folded = constellation?.folded(unit)
                && constellation?.detailed(unit, level, session.selected());
            let lines = (constellation?.detailed(unit, level, session.selected()) && !folded)
                .then(|| (props.hunks)(unit))
                .flatten();
            Some(
                constellation_card(&ConstellationCard {
                    tickets: props.tickets,
                    index: unit,
                    node,
                    level,
                    review: (props.review)(node),
                    selected: session.selected() == Some(unit),
                    rect,
                    fold,
                    lines,
                    folded,
                    hunk_open: constellation?.hunk_open(unit),
                    actions: CardActions {
                        toggle_hunk: card_action(on_action, CanvasAction::ToggleHunk(unit)),
                        toggle_reviewed: card_action(on_action, CanvasAction::ToggleReviewed(unit)),
                        toggle_reviewed_fold: card_action(
                            on_action,
                            CanvasAction::ToggleReviewedFold(unit),
                        ),
                        reveal_notes: card_action(on_action, CanvasAction::RevealNotes(unit)),
                        reset_size: card_action(on_action, CanvasAction::ResetSize(unit)),
                        open_file: card_action(on_action, CanvasAction::OpenFile(unit)),
                        resize: resize_action(on_action, props.bounds, unit),
                        range,
                        thread: thread_action(on_action),
                    },
                })
                .into_any_element(),
            )
        })
        .collect();
    let labels =
        (level != DetailLevel::Far).then_some(EdgeLabels { obstacles: &[], strict: false });
    canvas_layers(
        (viewport, session.zoom_percent()),
        scene,
        labels,
        cards,
        props.bounds,
        on_action,
        LayerFocus { fit_width: true, reset_zoom: false, lanes: false, light: CanvasLight::Even },
    )
}

fn resize_action(on_action: &CanvasHandler, bounds: &CanvasBounds, unit: usize) -> ResizeBegin {
    let (handler, bounds) = (on_action.clone(), bounds.clone());
    Rc::new(move |edge, position, cx| {
        handler(CanvasAction::Resize { unit, edge, at: local(&bounds, position) }, cx)
    })
}

fn thread_action(on_action: &CanvasHandler) -> ThreadAction {
    let handler = on_action.clone();
    Rc::new(move |intent, cx| handler(CanvasAction::Thread(intent), cx))
}

fn card_action(on_action: &CanvasHandler, action: CanvasAction) -> Rc<dyn Fn(&mut gpui::App)> {
    let handler = on_action.clone();
    Rc::new(move |cx| handler(action.clone(), cx))
}

#[derive(Clone, Copy)]
pub enum CanvasLight<'a> {
    Even,
    Members(&'a BTreeSet<usize>),
    Chain(&'a BTreeSet<usize>),
}

impl CanvasLight<'_> {
    fn edge_tone(self, edge: &SceneEdge) -> EdgeTone {
        match self {
            Self::Members(cards) | Self::Chain(cards)
                if !(cards.contains(&edge.from) && cards.contains(&edge.to)) =>
            {
                EdgeTone::Dimmed
            }
            Self::Chain(_) if edge.directed => EdgeTone::Lit,
            _ if edge.lit => EdgeTone::Lit,
            _ => EdgeTone::Faint,
        }
    }
}

#[derive(Clone, Copy)]
pub struct LayerFocus<'a> {
    pub fit_width: bool,
    pub reset_zoom: bool,
    pub lanes: bool,
    pub light: CanvasLight<'a>,
}

pub fn canvas_layers(
    (viewport, zoom_percent): (&Viewport, u8),
    scene: &Scene,
    labels: Option<EdgeLabels<'_>>,
    cards: Vec<AnyElement>,
    bounds: &CanvasBounds,
    on_action: &CanvasHandler,
    focus: LayerFocus<'_>,
) -> Div {
    let window = viewport.visible_world(CULL_MARGIN_PX);
    let frames: Vec<(&str, Rect)> = scene
        .frames
        .iter()
        .filter(|frame| frame.rect.intersects(&window))
        .map(|frame| (frame.title.as_str(), viewport.screen_rect(&frame.rect)))
        .collect();
    let inset = if focus.lanes { theme::SPACE_12_PX } else { 0.0 };
    let lanes = frames.iter().filter(|_| focus.lanes).map(|(_, rect)| lane(rect));
    let titles: Vec<(&str, Rect)> = frames
        .iter()
        .map(|(title, rect)| {
            let rect = if focus.lanes {
                let x = rect.x.max(0.0);
                Rect::new(
                    x,
                    rect.y,
                    (rect.right().min(viewport.size.0) - x).max(0.0),
                    FRAME_HEADER_PX,
                )
            } else {
                *rect
            };
            (*title, rect)
        })
        .filter(|(_, rect)| rect.width > 0.0)
        .collect();
    let mut segments = Vec::new();
    let mut arrows = Vec::new();
    let mut arrow_obstacles = Vec::new();
    let mut routed: Vec<(Vec<Point2>, &str, bool)> = Vec::new();
    let mut pinned: Vec<Div> = Vec::new();
    let mut obstacles: Vec<Rect> = scene
        .nodes
        .iter()
        .map(|node| viewport.screen_rect(node))
        .chain(labels.iter().flat_map(|rules| rules.obstacles.iter().copied()))
        .collect();
    if focus.lanes {
        obstacles.extend(titles.iter().map(|(title, rect)| Rect {
            width: label_width(title) + inset,
            height: FRAME_HEADER_PX,
            ..*rect
        }));
    }
    let strict = labels.as_ref().is_some_and(|rules| rules.strict);
    for (index, edge) in scene.edges.iter().enumerate() {
        let Some(route) = scene.route(index) else {
            continue;
        };
        let tone = focus.light.edge_tone(edge);
        if !route_bounds(route).is_some_and(|extent| extent.intersects(&window)) {
            continue;
        }
        let screen: Vec<Point2> = route.iter().map(|point| viewport.to_screen(*point)).collect();
        let smooth = rounded_polyline(&screen, CORNER_RADIUS_PX * viewport.scale);
        for pair in smooth.windows(2) {
            if let [a, b] = pair {
                segments.extend(dashed(*a, *b, edge.dash).into_iter().map(|(a, b)| (a, b, tone)));
            }
        }
        if let (true, [.., tail, tip]) = (edge.directed, smooth.as_slice()) {
            arrows.push((*tail, *tip, tone));
        }
        if strict && edge.directed {
            arrow_obstacles.extend(arrow_bounds(
                &screen,
                theme::CANVAS_ARROW_LENGTH_PX,
                theme::CANVAS_ARROW_HALF_WIDTH_PX,
            ));
        }
        match (edge.label.as_deref(), edge.pinned, labels.is_some()) {
            (Some(label), Some(at), _) => {
                let start = viewport.to_screen(at);
                let (width, height) = (label_width(label), theme::CANVAS_LABEL_HEIGHT_PX);
                obstacles.push(Rect::new(start.0, start.1 - height * HALF, width, height));
                pinned.push(edge_label(label, width, (start.0 + width * HALF, start.1)));
            }
            (Some(label), None, true) if tone != EdgeTone::Dimmed => {
                routed.push((screen, label, edge.lit || edge.dash.is_none()))
            }
            _ => {}
        }
    }
    let widths: Vec<(&[Point2], f32, bool)> = routed
        .iter()
        .map(|(route, label, primary)| (route.as_slice(), label_width(label), *primary))
        .collect();
    let placements = place_labels(
        &widths,
        &obstacles,
        &obstacles[..scene.nodes.len()],
        &arrow_obstacles,
        theme::CANVAS_LABEL_HEIGHT_PX,
        strict,
    );
    let labels: Vec<Div> = routed
        .iter()
        .zip(placements)
        .filter_map(|((_, label, _), at)| Some(edge_label(label, label_width(label), at?)))
        .collect();
    div()
        .absolute()
        .size_full()
        .overflow_hidden()
        .children(lanes)
        .child(edge_layer(segments.into(), arrows.into()))
        .children(titles.iter().map(|(title, rect)| frame_title(title, rect, inset)))
        .children(labels)
        .children(cards)
        .children(pinned)
        .children(minimap_layer(viewport, scene, viewport.size, on_action, bounds))
        .child(fit_control(viewport, zoom_percent, bounds, focus, on_action))
}

pub fn wire_layer(wire: (Point2, Point2)) -> Div {
    div()
        .absolute()
        .size_full()
        .child(edge_layer(Rc::from([(wire.0, wire.1, EdgeTone::Faint)]), Rc::default()))
}

fn card_skeleton() -> Div {
    let palette = theme::palette();
    let origin = theme::SPACE_32_PX;
    let cards = theme::CANVAS_SKELETON_CARDS.iter().map(|(x, y)| {
        div()
            .absolute()
            .left(px(origin + x))
            .top(px(origin + y))
            .w(px(theme::CANVAS_SKELETON_CARD_WIDTH_PX))
            .h(px(theme::CANVAS_SKELETON_CARD_HEIGHT_PX))
            .p(px(theme::SPACE_8_PX))
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(theme::RADIUS_MD_PX))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface_raised))
            .child(skeleton_line(theme::PR_SKELETON_ROW_WIDTHS[0]))
            .child(skeleton_line(theme::PR_SKELETON_ROW_WIDTHS[1]))
    });
    let trunks = theme::CANVAS_SKELETON_TRUNKS.iter().map(|(x, top, height)| {
        div()
            .absolute()
            .left(px(origin + x))
            .top(px(origin + top))
            .w(px(1.0))
            .h(px(*height))
            .bg(rgb(palette.border))
    });
    div().relative().size_full().children(trunks).children(cards)
}

fn placeholder((line, detail, action): StateLine, on_action: &CanvasHandler) -> Div {
    let action = action.map(|(label, canvas_action)| {
        div()
            .flex()
            .pt_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(secondary_button(
                NODE_CANVAS_ANALYSE_ID,
                label,
                action_click(on_action, canvas_action),
            ))
    });
    div().absolute().size_full().p_3().child(
        empty_state(line, detail.map(Into::into), NODE_CANVAS_STATE_SELECTOR).children(action),
    )
}

type StateLine = (&'static str, Option<&'static str>, Option<(&'static str, CanvasAction)>);

fn state_line(state: &AnalysisState) -> Option<StateLine> {
    match state {
        AnalysisState::Absent => Some((
            copy::CONSTELLATION_ABSENT.as_str(),
            None,
            Some((copy::CONSTELLATION_ANALYSE.as_str(), CanvasAction::Analyse)),
        )),
        AnalysisState::Failed => Some((
            copy::CONSTELLATION_FAILED.as_str(),
            Some(copy::CONSTELLATION_FAILED_DETAIL.as_str()),
            Some((copy::CONSTELLATION_RETRY.as_str(), CanvasAction::Analyse)),
        )),
        AnalysisState::Unlinked => Some((
            copy::CONSTELLATION_UNLINKED.as_str(),
            Some(copy::CONSTELLATION_UNLINKED_DETAIL.as_str()),
            Some((copy::CONSTELLATION_OPEN_REPOSITORY.as_str(), CanvasAction::OpenRepository)),
        )),
        AnalysisState::Idle | AnalysisState::Loading | AnalysisState::Ready(_) => None,
    }
}

fn key_action(key: &str, secondary: bool, bounds: &CanvasBounds) -> Option<CanvasAction> {
    let at = canvas_centre(bounds);
    match (secondary, key) {
        (true, KEY_PLUS | KEY_EQUALS) => Some(CanvasAction::Zoom { direction: 1, at }),
        (true, KEY_MINUS) => Some(CanvasAction::Zoom { direction: -1, at }),
        (true, KEY_ZERO) => Some(CanvasAction::Fit),
        (false, KEY_RIGHT) => Some(CanvasAction::Step(1)),
        (false, KEY_LEFT) => Some(CanvasAction::Step(-1)),
        (false, KEY_DELETE | KEY_BACKSPACE) => Some(CanvasAction::Delete),
        _ => None,
    }
}

pub fn node_canvas(props: &NodeCanvas<'_>, on_action: &CanvasHandler) -> Div {
    let body = match (props.session.scene(), state_line(props.session.state())) {
        (Some(scene), None) => content(props, scene, on_action),
        (_, Some(line)) => placeholder(line, on_action),
        (None, None) => div()
            .debug_selector(|| NODE_CANVAS_STATE_SELECTOR.to_owned())
            .absolute()
            .size_full()
            .child(card_skeleton()),
    };
    canvas_frame(props.focus, props.bounds, body, on_action)
}

pub fn visible_cards<E: IntoElement>(
    scene: &Scene,
    viewport: &Viewport,
    mut build: impl FnMut(usize, Rect) -> Option<E>,
) -> Vec<AnyElement> {
    visible_indices(&scene.nodes, viewport, CULL_MARGIN_PX)
        .into_iter()
        .filter_map(|slot| build(slot, viewport.screen_rect(scene.nodes.get(slot)?)))
        .map(IntoElement::into_any_element)
        .collect()
}

pub fn framed_canvas(
    focus: &FocusHandle,
    bounds: &CanvasBounds,
    body: Div,
    on_action: &CanvasHandler,
) -> Div {
    div()
        .flex()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(canvas_frame(focus, bounds, body, on_action))
}

fn canvas_frame(
    focus: &FocusHandle,
    bounds: &CanvasBounds,
    body: Div,
    on_action: &CanvasHandler,
) -> Div {
    let measure = measure_layer(bounds);
    let bounds = bounds.clone();
    let track = focus.clone();
    let on_down = {
        let (bounds, handler) = (bounds.clone(), on_action.clone());
        move |event: &gpui::MouseDownEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
            window.focus(&track, cx);
            handler(CanvasAction::DragBegin(local(&bounds, event.position)), cx);
        }
    };
    let on_move = {
        let (bounds, handler) = (bounds.clone(), on_action.clone());
        move |event: &gpui::MouseMoveEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            if event.pressed_button == Some(MouseButton::Left) {
                handler(CanvasAction::DragMove(local(&bounds, event.position)), cx);
            }
        }
    };
    let on_up = {
        let handler = on_action.clone();
        move |_: &gpui::MouseUpEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            handler(CanvasAction::DragEnd, cx)
        }
    };
    let on_up_out = on_up.clone();
    let on_scroll = {
        let (bounds, handler) = (bounds.clone(), on_action.clone());
        move |event: &gpui::ScrollEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            let delta = event.delta.pixel_delta(px(theme::CANVAS_WHEEL_LINE_PX));
            let (delta_x, delta_y) = (f32::from(delta.x), f32::from(delta.y));
            handler(
                if event.modifiers.secondary(cx) {
                    CanvasAction::Pinch {
                        delta: (-delta_y * theme::CANVAS_WHEEL_ZOOM_PER_PX).exp() - 1.0,
                        at: local(&bounds, event.position),
                        phase: None,
                    }
                } else {
                    CanvasAction::Wheel { delta_x, delta_y }
                },
                cx,
            );
            cx.stop_propagation();
        }
    };
    let on_pinch = {
        let (bounds, handler) = (bounds.clone(), on_action.clone());
        move |event: &gpui::PinchEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            handler(
                CanvasAction::Pinch {
                    delta: event.delta,
                    at: local(&bounds, event.position),
                    phase: Some(event.phase),
                },
                cx,
            );
            cx.stop_propagation();
        }
    };
    let on_key = {
        let handler = on_action.clone();
        move |event: &gpui::KeyDownEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            let secondary = event.keystroke.modifiers.secondary(cx);
            if let Some(action) = key_action(event.keystroke.key.as_str(), secondary, &bounds) {
                handler(action, cx);
                cx.stop_propagation();
            }
        }
    };
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .track_focus(focus)
        .on_mouse_down(MouseButton::Left, on_down)
        .on_mouse_move(on_move)
        .on_mouse_up(MouseButton::Left, on_up)
        .on_mouse_up_out(MouseButton::Left, on_up_out)
        .on_scroll(on_scroll)
        .on_pinch(on_pinch)
        .on_key_down(on_key)
        .child(measure)
        .child(body)
}
