use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Hsla, MouseButton, ScrollHandle, SharedString, div, linear_color_stop,
    linear_gradient, px, rgb,
};
use review_analysis::WalkUnit;
use shared_types::DiffLine;

use crate::atoms::{IconName, diff_line, hover_wash, icon, pressable};
use crate::copy;
use crate::element_ids::{
    constellation_card_id, constellation_diff_id, constellation_line_id, constellation_reviewed_id,
};
use crate::model::{
    CardNote, DetailLevel, Emphasis, FoldView, NEAR_DIFF_LINES, NodeProgress, Rect, syntax_language,
};
use crate::molecules::{icon_label, review_mark_toggle};
use crate::theme;

pub type DiffScrolls = Rc<RefCell<HashMap<usize, ScrollHandle>>>;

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
    pub hunk_open: bool,
    pub scroll: ScrollHandle,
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

fn inner_width(props: &ConstellationCard<'_>) -> f32 {
    props.rect.width - (theme::CANVAS_CARD_PADDING_PX + theme::CANVAS_CARD_BORDER_PX) * 2.0
}

fn line_width(line: &DiffLine) -> f32 {
    line.content.chars().count() as f32 * theme::DIFF_FONT_PX * theme::DIFF_CHAR_ADVANCE_RATIO
        + theme::DIFF_GUTTER_WIDTH_PX
        + theme::DIFF_MARKER_WIDTH_PX
        + theme::DIFF_BAR_WIDTH_PX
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

fn diff_block(props: &ConstellationCard<'_>, lines: &[DiffLine]) -> Div {
    let shown = if props.hunk_open { lines.len() } else { lines.len().min(NEAR_DIFF_LINES) };
    let emphasis = Emphasis { language: syntax_language(&props.node.path), changed: None };
    let visible = inner_width(props);
    let width = lines.iter().take(shown).map(line_width).fold(visible, f32::max);
    let surface = rgb(theme::palette().surface);
    let offset = props.scroll.offset().x;
    let at_end = offset <= px(visible - width);
    let fade = (width > visible && !at_end).then(|| {
        div().absolute().top_0().right_0().h_full().w(px(theme::CANVAS_DIFF_FADE_PX)).bg(
            linear_gradient(
                theme::CANVAS_DIFF_FADE_ANGLE_DEG,
                linear_color_stop(Hsla::from(surface).opacity(0.0), 0.0),
                linear_color_stop(surface, 1.0),
            ),
        )
    });
    let shown_lines = &lines[..shown];
    let anchor = |note: &CardNote| {
        shown_lines.iter().position(|line| line.new_lineno.map(i64::from) == Some(note.line))
    };
    let rows = shown_lines.iter().enumerate().flat_map(|(position, line)| {
        let row = div().flex_none().h(px(theme::DIFF_ROW_HEIGHT_PX)).flex().child(diff_line(
            &[line.new_lineno.or(line.old_lineno)],
            Some(line.origin),
            false,
            SharedString::from(line.content.trim_end_matches(['\r', '\n']).to_owned()),
            &emphasis,
        ));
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
        let anchored = props.review.notes.iter().filter(move |note| anchor(note) == Some(position));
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
        .child(
            div()
                .relative()
                .flex_none()
                .child(
                    div()
                        .id(constellation_diff_id(props.index))
                        .w(px(visible))
                        .h(
                            px((shown + props.review.notes.len()) as f32
                                * theme::DIFF_ROW_HEIGHT_PX),
                        )
                        .overflow_x_scroll()
                        .track_scroll(&props.scroll)
                        .restrict_scroll_to_axis()
                        .bg(surface)
                        .child(div().flex().flex_col().w(px(width)).children(rows)),
                )
                .children(fade),
        )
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
    let title = div()
        .flex_none()
        .min_w_0()
        .line_clamp(theme::CANVAS_TITLE_MAX_LINES)
        .when(far, meta_text)
        .when(!far, |title| {
            title
                .text_size(px(theme::CANVAS_TITLE_TEXT_PX))
                .line_height(px(theme::CANVAS_TITLE_LINE_PX))
        })
        .text_color(rgb(palette.text))
        .child(SharedString::from(copy::constellation_step_title(node.step, &node.title)));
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
    let location = meta_text(div().flex_none().min_w_0().truncate())
        .text_color(rgb(palette.text_faint))
        .child(SharedString::from(copy::constellation_location(&node.path, node.lines)));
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
        .child(heading)
        .child(location)
        .child(footer)
        .children(props.lines.map(|lines| diff_block(props, lines)))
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
