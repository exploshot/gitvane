use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, MouseButton, MouseMoveEvent, Pixels, Point, ScrollEvent, SharedString,
    Stateful, div, px, rgb,
};
use gpui_base::{InteractiveElementExt as _, v_flex};
use gpui_component::scroll::ScrollableElement;
use review_analysis::WalkUnit;

use crate::atoms::{
    IconButtonKind, IconName, RangeAction, TooltipExt, hover_wash, icon, icon_button, press,
    range_background, ranged, scrolling_diff_line,
};
use crate::copy;
use crate::element_ids::{
    CONSTELLATION_CODE_PREFIX, CONSTELLATION_RESIZE_PREFIXES, constellation_card_id,
    constellation_line_id, constellation_location_id, constellation_open_id,
    constellation_reviewed_id, constellation_title_id, diff_ticket_id,
};
use crate::model::{
    CARD_GUTTERS, CardEdge, CardHunk, CardNote, CardThread, DetailLevel, FoldView, LineAnchor,
    LineRange, NEAR_DIFF_LINES, NodeProgress, RangeGesture, Rect, diff_text,
};
use crate::molecules::{TicketLinks, icon_label, review_mark_toggle};
use crate::organisms::{ThreadAction, inline_thread};
use crate::theme::{self, ThemeStyle};

const RESIZE_EDGES: [CardEdge; 3] = [CardEdge::Right, CardEdge::Bottom, CardEdge::Corner];
const CARD_RANGE_HUNK: usize = 0;

pub struct CardFold {
    pub view: FoldView,
    pub on_toggle: Rc<dyn Fn(&mut App)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CardReview {
    pub progress: Option<NodeProgress>,
    pub notes: Vec<CardNote>,
    pub threads: Vec<CardThread>,
    pub saving: bool,
    pub range: LineRange,
}

pub type ResizeBegin = Rc<dyn Fn(CardEdge, Point<Pixels>, &mut App)>;

pub struct CardActions {
    pub resize: ResizeBegin,
    pub reset_size: Rc<dyn Fn(&mut App)>,
    pub toggle_hunk: Rc<dyn Fn(&mut App)>,
    pub toggle_reviewed: Rc<dyn Fn(&mut App)>,
    pub toggle_reviewed_fold: Rc<dyn Fn(&mut App)>,
    pub reveal_notes: Rc<dyn Fn(&mut App)>,
    pub open_file: Rc<dyn Fn(&mut App)>,
    pub range: Option<RangeAction>,
    pub thread: ThreadAction,
}

pub struct ConstellationCard<'a> {
    pub index: usize,
    pub node: &'a WalkUnit,
    pub level: DetailLevel,
    pub review: CardReview,
    pub selected: bool,
    pub rect: Rect,
    pub fold: Option<CardFold>,
    pub lines: Option<&'a CardHunk>,
    pub folded: bool,
    pub hunk_open: bool,
    pub actions: CardActions,
    pub tickets: Option<TicketLinks<'a>>,
}

fn reviewed(props: &ConstellationCard<'_>) -> bool {
    props.review.progress.is_some_and(|progress| progress.complete())
}

fn progress_bar(progress: Option<NodeProgress>) -> Div {
    let palette = theme::palette();
    let fraction = progress.map(|progress| progress.fraction());
    div()
        .flex_none()
        .w_full()
        .h(px(theme::CANVAS_PROGRESS_HEIGHT_PX))
        .bg(rgb(palette.border))
        .children(
            fraction
                .filter(|fraction| *fraction > 0.0)
                .map(|fraction| div().h_full().w(gpui::relative(fraction)).bg(rgb(palette.accent))),
        )
}

fn hunk_control(props: &ConstellationCard<'_>, text: String) -> Div {
    let toggle = Rc::clone(&props.actions.toggle_hunk);
    div()
        .flex_none()
        .h(px(theme::sized(theme::ROW_H_DENSE_PX)))
        .flex()
        .items_center()
        .type_secondary()
        .text_color(rgb(theme::palette().accent))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            toggle(cx);
            cx.stop_propagation();
        })
        .child(SharedString::from(text))
}

fn note_row(note: &CardNote) -> AnyElement {
    let palette = theme::palette();
    layout::inline(px(theme::SPACE_4_PX))
        .flex_none()
        .h(px(theme::sized(theme::ROW_H_DENSE_PX)))
        .px(px(theme::SPACE_8_PX))
        .bg(palette.accent_bg.rgba())
        .type_secondary()
        .text_color(rgb(palette.text))
        .child(icon(IconName::MessageSquare, palette.text_muted))
        .child(div().flex_none().text_color(rgb(palette.text_muted)).child(note.author.clone()))
        .child(layout::flexible().truncate().child(note.body.clone()))
        .into_any_element()
}

fn thread_row(props: &ConstellationCard<'_>, thread: &CardThread) -> AnyElement {
    div()
        .flex_none()
        .h(px(thread.block.rows as f32 * theme::sized(theme::ROW_H_DENSE_PX)))
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(inline_thread(&thread.block, Some(&props.actions.thread), props.tickets))
        .into_any_element()
}

fn diff_block(props: &ConstellationCard<'_>, hunk: &CardHunk) -> Div {
    let lines = &hunk.lines;
    let emphases = &hunk.emphases;
    let shown = if props.hunk_open { lines.len() } else { lines.len().min(NEAR_DIFF_LINES) };
    let shown_lines = &lines[..shown];
    let anchor = |note_line: i64| {
        shown_lines.iter().position(|line| line.new_lineno.map(i64::from) == Some(note_line))
    };
    let rows = shown_lines.iter().enumerate().flat_map(|(position, line)| {
        let text = SharedString::from(diff_text(&line.content).into_owned());
        let at = LineAnchor { file: props.index, hunk: CARD_RANGE_HUNK, index: position as u32 };
        let marked =
            props.review.range.marks(at, line.origin, line.old_lineno, line.new_lineno, None);
        let content = scrolling_diff_line(
            &[line.new_lineno.or(line.old_lineno); CARD_GUTTERS],
            Some(line.origin),
            text,
            &emphases[position],
            props.tickets.and_then(|tickets| {
                let id = || diff_ticket_id(props.index, line.old_lineno, line.new_lineno);
                tickets.comment_wrap(id, &diff_text(&line.content), &emphases[position])
            }),
        )
        .when(marked, |content| content.bg(rgb(range_background(Some(line.origin)))));
        let row =
            div().flex_none().h(px(theme::sized(theme::ROW_H_DENSE_PX))).flex().child(content);
        let row = match &props.actions.range {
            Some(action) => {
                let extend = Rc::clone(action);
                hover_wash(
                    ranged(
                        row.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                        constellation_line_id(props.index, position),
                        at,
                        action,
                    )
                    .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
                        if event.dragging() {
                            extend(RangeGesture::Extend(at), cx);
                        }
                    }),
                )
                .into_any_element()
            }
            None => row.into_any_element(),
        };
        let anchored_notes =
            props.review.notes.iter().filter(move |note| anchor(note.line) == Some(position));
        let anchored_threads =
            props.review.threads.iter().filter(move |thread| anchor(thread.line) == Some(position));
        std::iter::once(row)
            .chain(anchored_notes.map(note_row))
            .chain(anchored_threads.map(move |thread| thread_row(props, thread)))
    });
    let unanchored_notes = props.review.notes.iter().filter(|note| anchor(note.line).is_none());
    let unanchored_threads =
        props.review.threads.iter().filter(|thread| anchor(thread.line).is_none());
    let rows = rows
        .chain(unanchored_notes.map(note_row))
        .chain(unanchored_threads.map(|thread| thread_row(props, thread)));
    let control = (lines.len() > NEAR_DIFF_LINES).then(|| {
        hunk_control(
            props,
            if props.hunk_open {
                copy::CONSTELLATION_HUNK_COLLAPSE.to_owned()
            } else {
                copy::constellation_more_lines(lines.len() - NEAR_DIFF_LINES)
            },
        )
    });
    let code = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .bg(rgb(theme::palette().surface))
        .child(v_flex().min_w_full().children(rows))
        .overflow_scrollbar()
        .id((CONSTELLATION_CODE_PREFIX, props.index))
        .yield_exhausted();
    v_flex()
        .flex_1()
        .min_h_0()
        .on_scroll(|event: &ScrollEvent, window, cx| {
            let delta = event.delta.pixel_delta(window.line_height());
            if !event.modifiers.secondary(cx) && delta.x.abs() > delta.y.abs() {
                cx.stop_propagation();
            }
        })
        .child(code)
        .children(control)
}

fn fold_chip(fold: &CardFold) -> Div {
    let label = if fold.view.expanded {
        copy::CONSTELLATION_FOLD_OPEN.to_owned()
    } else {
        copy::constellation_fold_closed(fold.view.hunks)
    };
    toggle_chip(label, Rc::clone(&fold.on_toggle))
}

fn reviewed_fold_chip(props: &ConstellationCard<'_>) -> Option<Div> {
    (reviewed(props) && (props.lines.is_some() || props.folded)).then(|| {
        let label = if props.folded {
            copy::CONSTELLATION_REVIEWED_EXPAND
        } else {
            copy::CONSTELLATION_FOLD_OPEN
        };
        toggle_chip(label.to_owned(), Rc::clone(&props.actions.toggle_reviewed_fold))
    })
}

fn toggle_chip(label: String, toggle: Rc<dyn Fn(&mut App)>) -> Div {
    meta_text(div())
        .text_color(rgb(theme::palette().accent))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            toggle(cx);
            cx.stop_propagation();
        })
        .child(SharedString::from(label))
}

fn meta_text(text: Div) -> Div {
    text.text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .line_height(px(theme::sized(theme::CANVAS_META_LINE_PX)))
}

fn reviewed_control(props: &ConstellationCard<'_>) -> Option<Div> {
    props.review.progress?;
    if props.lines.is_none() && !props.folded {
        return None;
    }
    let action = Rc::clone(&props.actions.toggle_reviewed);
    Some(
        review_mark_toggle(
            constellation_reviewed_id(props.index),
            reviewed(props),
            !props.review.saving,
            None,
            move |_, _, cx| action(cx),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
    )
}

fn open_control(props: &ConstellationCard<'_>) -> Stateful<Div> {
    let open = Rc::clone(&props.actions.open_file);
    icon_button(
        constellation_open_id(props.index),
        IconName::Maximize2,
        copy::CONSTELLATION_OPEN_DIFF.as_str(),
        IconButtonKind::Compact,
        press(move |_, _, cx| open(cx)),
    )
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn notes_mark(props: &ConstellationCard<'_>) -> Option<Div> {
    let notes = props.review.notes.len() + props.review.threads.len();
    let reveal = Rc::clone(&props.actions.reveal_notes);
    (notes > 0).then(|| {
        icon_label(icon(IconName::MessageSquare, theme::palette().accent), notes.to_string())
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                reveal(cx);
                cx.stop_propagation();
            })
    })
}

fn body(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let node = props.node;
    let far = props.level == DetailLevel::Far && props.lines.is_none();
    let full_title = SharedString::from(copy::numbered_step_title(node.step, &node.title));
    let title = div()
        .flex_none()
        .min_w_0()
        .line_clamp(theme::CANVAS_TITLE_MAX_LINES)
        .text_ellipsis()
        .when(far, meta_text)
        .when(!far, |title| {
            title
                .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
                .line_height(px(theme::sized(theme::CANVAS_TITLE_LINE_PX)))
        })
        .text_color(rgb(palette.text))
        .id(constellation_title_id(props.index))
        .hint(full_title.clone())
        .child(full_title);
    let heading = layout::row(px(theme::SPACE_4_PX))
        .flex_none()
        .items_start()
        .children(reviewed(props).then(|| icon(IconName::Check, palette.success)))
        .child(title.flex_1())
        .children(reviewed_control(props))
        .children((!far).then(|| open_control(props)));
    if far {
        return v_flex().justify_center().flex_1().child(heading);
    }
    let full_location = SharedString::from(copy::constellation_location(&node.path, node.lines));
    let location = meta_text(div().flex_none().min_w_0().truncate())
        .text_color(rgb(palette.text_faint))
        .id(constellation_location_id(props.index))
        .hint(full_location.clone())
        .child(full_location);
    let footer = meta_text(div())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .text_color(rgb(palette.text_muted))
        .child(SharedString::from(copy::constellation_changes(node.additions, node.deletions)))
        .children(
            (node.nodes.len() > 1)
                .then(|| SharedString::from(copy::constellation_linked(node.nodes.len()))),
        )
        .children(notes_mark(props))
        .children(props.fold.as_ref().map(fold_chip))
        .children(reviewed_fold_chip(props));
    v_flex()
        .gap(px(theme::SPACE_4_PX))
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(heading)
        .child(location)
        .child(footer)
        .children(props.lines.map(|lines| diff_block(props, lines)))
}

fn resize_handle(props: &ConstellationCard<'_>, edge: CardEdge) -> Stateful<Div> {
    let begin = Rc::clone(&props.actions.resize);
    let reset = Rc::clone(&props.actions.reset_size);
    let thickness = px(theme::CANVAS_RESIZE_HANDLE_PX);
    let handle = div().id((CONSTELLATION_RESIZE_PREFIXES[edge as usize], props.index)).absolute();
    let handle = match edge {
        CardEdge::Right => handle.top_0().bottom_0().right_0().w(thickness).cursor_ew_resize(),
        CardEdge::Bottom => handle.left_0().right_0().bottom_0().h(thickness).cursor_ns_resize(),
        CardEdge::Corner => {
            handle.right_0().bottom_0().w(thickness).h(thickness).cursor_nwse_resize()
        }
    };
    handle
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            begin(edge, event.position, cx);
            cx.stop_propagation();
        })
        .on_double_click(move |_, _, cx| reset(cx))
}

pub fn constellation_card(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let selector = constellation_card_id(props.index);
    gpui_base::v_flex()
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .overflow_hidden()
        .rounded(px(theme::RADIUS_MD_PX))
        .border(px(theme::CANVAS_CARD_BORDER_PX))
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .child(div().flex().flex_1().min_h_0().p(px(theme::SPACE_8_PX)).child(body(props)))
        .child(progress_bar(props.review.progress))
        .when(props.lines.is_some(), |card| {
            card.children(RESIZE_EDGES.map(|edge| resize_handle(props, edge)))
        })
}
