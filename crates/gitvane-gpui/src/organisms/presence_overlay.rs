use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, MouseMoveEvent, Stateful, div, px, rgb};

use super::node_canvas::local;
use crate::atoms::ActionHandler;
use crate::element_ids::{MULTIPLAN_CURSOR_PREFIX, MULTIPLAN_OVERLAY_ID, prefixed_id};
use crate::model::{CanvasBounds, Point2, PresenceMark, Rect, Viewport};
use crate::theme::{self, ThemeStyle};

fn cursor(mark: &PresenceMark, (x, y): Point2, tone: u32) -> Div {
    let selector = prefixed_id(MULTIPLAN_CURSOR_PREFIX, &mark.id);
    let corner = px(theme::PRESENCE_CURSOR_PX);
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .left(px(x))
        .top(px(y))
        .flex()
        .items_start()
        .child(div().flex_none().size(corner).rounded_tr(corner).rounded_b(corner).bg(rgb(tone)))
        .child(
            div()
                .mt(corner)
                .px_1()
                .max_w(px(theme::PRESENCE_NAME_MAX_WIDTH_PX))
                .truncate()
                .rounded(px(theme::RADIUS_MD_PX))
                .bg(rgb(tone))
                .type_secondary()
                .text_color(rgb(theme::palette().on_accent))
                .child(mark.name.clone()),
        )
}

fn outline(rect: &Rect, tone: u32) -> Div {
    let frame = rect.inflated(theme::PRESENCE_OUTLINE_GAP_PX);
    div()
        .absolute()
        .left(px(frame.x))
        .top(px(frame.y))
        .w(px(frame.width))
        .h(px(frame.height))
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(tone))
}

pub fn presence_overlay(
    marks: &[PresenceMark],
    viewport: &Viewport,
    bounds: &CanvasBounds,
    on_point: &ActionHandler<Option<Point2>>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let tones = [palette.teal, palette.pink, palette.blue, palette.warning, palette.success];
    let toned = |mark: &PresenceMark| tones.get(mark.tone % tones.len()).copied();
    let bounds = bounds.clone();
    let (moved, left) = (Rc::clone(on_point), Rc::clone(on_point));
    div()
        .id(MULTIPLAN_OVERLAY_ID)
        .absolute()
        .size_full()
        .children(marks.iter().filter_map(|mark| {
            Some(outline(&viewport.screen_rect(&mark.selection?), toned(mark)?))
        }))
        .children(
            marks.iter().filter_map(|mark| {
                Some(cursor(mark, viewport.to_screen(mark.cursor?), toned(mark)?))
            }),
        )
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            moved(Some(local(&bounds, event.position)), cx)
        })
        .on_hover(move |hovered, _, cx| {
            if !*hovered {
                left(None, cx)
            }
        })
}
