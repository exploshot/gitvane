use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, MouseButton, SharedString, div, px, rgb};
use review_analysis::WalkUnit;
use shared_types::DiffLine;

use crate::atoms::{IconName, TooltipExt, hover_wash, icon, pressable, wrapped_diff_line};
use crate::copy;
use crate::element_ids::{
    constellation_card_id, constellation_clip_id, constellation_line_id, constellation_location_id,
    constellation_reviewed_id, constellation_title_id,
};
use crate::model::{
    CardNote, DetailLevel, Emphasis, FoldView, NEAR_DIFF_LINES, NodeProgress, Rect, clipped_line,
    diff_text, syntax_language, visible_rows,
};
use crate::molecules::{icon_label, review_mark_toggle};
use crate::theme;

pub struct CardFold {
    pub view: FoldView,
    pub on_toggle: Rc<dyn Fn(&mut App)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CardReview {
    pub progress: Option<NodeProgress>,
    pub notes: Vec<CardNote>,
    pub saving: bool,
}

pub type LineComment = Rc<dyn Fn(usize, &mut App)>;

pub struct CardActions {
    pub toggle_hunk: Rc<dyn Fn(&mut App)>,
    pub toggle_reviewed: Rc<dyn Fn(&mut App)>,
    pub comment: Option<LineComment>,
}

pub struct ConstellationCard<'a> {
    pub index: usize,
    pub node: &'a WalkUnit,
    pub level: DetailLevel,
    pub review: CardReview,
    pub selected: bool,
    pub rect: Rect,
    pub fold: Option<CardFold>,
    pub lines: Option<&'a [DiffLine]>,
    pub rows: Option<&'a [usize]>,
    pub hunk_open: bool,
    pub actions: CardActions,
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
        .h(px(theme::DIFF_ROW_HEIGHT_PX))
        .flex()
        .items_center()
        .text_xs()
        .text_color(rgb(theme::palette().accent))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            toggle(cx);
            cx.stop_propagation();
        })
        .child(SharedString::from(text))
}

fn note_row(note: &CardNote) -> AnyElement {
    let palette = theme::palette();
    div()
        .flex_none()
        .h(px(theme::DIFF_ROW_HEIGHT_PX))
        .flex()
        .items_center()
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .px(px(theme::CANVAS_CARD_PADDING_PX))
        .bg(palette.accent_bg.rgba())
        .text_xs()
        .text_color(rgb(palette.text))
        .child(icon(IconName::MessageSquare, palette.text_muted))
        .child(div().flex_none().text_color(rgb(palette.text_muted)).child(note.author.clone()))
        .child(div().flex_1().min_w_0().truncate().child(note.body.clone()))
        .into_any_element()
}

fn clip_hint(text: &SharedString) -> SharedString {
    let head: String = text.chars().take(theme::DIFF_CLIP_HINT_CHARS).collect();
    SharedString::from(format!("{head}{}", copy::ELLIPSIS))
}

fn diff_block(props: &ConstellationCard<'_>, lines: &[DiffLine], wrapped: &[usize]) -> Div {
    let shown = if props.hunk_open { lines.len() } else { lines.len().min(NEAR_DIFF_LINES) };
    let emphasis = Emphasis { language: syntax_language(&props.node.path), changed: None };
    let surface = rgb(theme::palette().surface);
    let shown_lines = &lines[..shown];
    let anchor = |note: &CardNote| {
        shown_lines.iter().position(|line| line.new_lineno.map(i64::from) == Some(note.line))
    };
    let rows =
        shown_lines.iter().zip(wrapped).enumerate().flat_map(|(position, (line, wrapped))| {
            let height = visible_rows(*wrapped) as f32 * theme::DIFF_ROW_HEIGHT_PX;
            let text = SharedString::from(diff_text(&line.content).into_owned());
            let clip = clipped_line(*wrapped).then(|| {
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .px(px(theme::CANVAS_CARD_GAP_PX))
                    .bg(surface)
                    .text_color(rgb(theme::palette().text_muted))
                    .id(constellation_clip_id(props.index, position))
                    .hint(clip_hint(&text))
                    .child(copy::ELLIPSIS)
            });
            let row = div().relative().flex_none().h(px(height)).flex().child(wrapped_diff_line(
                &[line.new_lineno.or(line.old_lineno)],
                Some(line.origin),
                text,
                &emphasis,
            ));
            let row = row.children(clip);
            let row = match &props.actions.comment {
                Some(comment) => {
                    let comment = Rc::clone(comment);
                    hover_wash(pressable(
                        row.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                        constellation_line_id(props.index, position),
                        true,
                        move |_, _, cx| comment(position, cx),
                    ))
                    .into_any_element()
                }
                None => row.into_any_element(),
            };
            let anchored =
                props.review.notes.iter().filter(move |note| anchor(note) == Some(position));
            std::iter::once(row).chain(anchored.map(note_row))
        });
    let unanchored = props.review.notes.iter().filter(|note| anchor(note).is_none());
    let rows = rows.chain(unanchored.map(note_row));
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
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(div().flex().flex_col().flex_none().w_full().bg(surface).children(rows))
        .children(control)
}

fn fold_chip(fold: &CardFold) -> Div {
    let toggle = Rc::clone(&fold.on_toggle);
    let label = if fold.view.expanded {
        copy::CONSTELLATION_FOLD_OPEN.to_owned()
    } else {
        copy::constellation_fold_closed(fold.view.hunks)
    };
    meta_text(div())
        .text_color(rgb(theme::palette().accent))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            toggle(cx);
            cx.stop_propagation();
        })
        .child(SharedString::from(label))
}

fn meta_text(text: Div) -> Div {
    text.text_size(px(theme::CANVAS_META_TEXT_PX)).line_height(px(theme::CANVAS_META_LINE_PX))
}

fn reviewed_control(props: &ConstellationCard<'_>) -> Option<Div> {
    props.review.progress?;
    props.lines?;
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

fn notes_mark(notes: usize) -> Option<Div> {
    (notes > 0).then(|| {
        icon_label(icon(IconName::MessageSquare, theme::palette().text_muted), notes.to_string())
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
                .text_size(px(theme::CANVAS_TITLE_TEXT_PX))
                .line_height(px(theme::CANVAS_TITLE_LINE_PX))
        })
        .text_color(rgb(palette.text))
        .id(constellation_title_id(props.index))
        .hint(full_title.clone())
        .child(full_title);
    let heading = div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .children(reviewed(props).then(|| icon(IconName::Check, palette.success)))
        .child(title.flex_1())
        .children(reviewed_control(props));
    if far {
        return div().flex().flex_col().justify_center().flex_1().child(heading);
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
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .text_color(rgb(palette.text_muted))
        .child(SharedString::from(copy::constellation_changes(node.additions, node.deletions)))
        .children(
            (node.nodes.len() > 1)
                .then(|| SharedString::from(copy::constellation_linked(node.nodes.len()))),
        )
        .children(notes_mark(props.review.notes.len()))
        .children(props.fold.as_ref().map(fold_chip));
    div()
        .flex()
        .flex_col()
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(heading)
        .child(location)
        .child(footer)
        .children(props.lines.zip(props.rows).map(|(lines, rows)| diff_block(props, lines, rows)))
}

pub fn constellation_card(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let selector = constellation_card_id(props.index);
    div()
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(theme::CANVAS_CARD_RADIUS_PX))
        .border(px(theme::CANVAS_CARD_BORDER_PX))
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .child(
            div().flex().flex_1().min_h_0().p(px(theme::CANVAS_CARD_PADDING_PX)).child(body(props)),
        )
        .child(progress_bar(props.review.progress))
}
