use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Div, Hsla, MouseButton, ScrollHandle, SharedString, div, linear_color_stop,
    linear_gradient, px, rgb,
};
use review_analysis::WalkUnit;
use shared_types::DiffLine;

use crate::atoms::{diff_line, skeleton_line};
use crate::copy;
use crate::element_ids::{constellation_card_id, constellation_diff_id};
use crate::model::{
    DetailLevel, Emphasis, FoldView, NEAR_DIFF_LINES, NodeProgress, Rect, syntax_language,
};
use crate::theme;

pub type DiffScrolls = Rc<RefCell<HashMap<usize, ScrollHandle>>>;

pub struct CardFold {
    pub view: FoldView,
    pub on_toggle: Rc<dyn Fn(&mut App)>,
}

pub struct ConstellationCard<'a> {
    pub index: usize,
    pub node: &'a WalkUnit,
    pub level: DetailLevel,
    pub detailed: bool,
    pub progress: Option<NodeProgress>,
    pub selected: bool,
    pub rect: Rect,
    pub fold: Option<CardFold>,
    pub lines: Option<&'a [DiffLine]>,
    pub hunk_open: bool,
    pub scroll: ScrollHandle,
    pub on_toggle_hunk: Rc<dyn Fn(&mut App)>,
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

fn diff_skeleton() -> Div {
    theme::PR_SKELETON_ROW_WIDTHS
        .iter()
        .fold(div().flex().flex_col().gap_2().pt_2(), |column, width| {
            column.child(skeleton_line(*width))
        })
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
    let toggle = Rc::clone(&props.on_toggle_hunk);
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

fn diff_block(props: &ConstellationCard<'_>) -> Div {
    let Some(lines) = props.lines else {
        return diff_skeleton();
    };
    let shown = if props.hunk_open { lines.len() } else { lines.len().min(NEAR_DIFF_LINES) };
    let emphasis = Emphasis { language: syntax_language(&props.node.path), changed: None };
    let visible = inner_width(props);
    let width = lines.iter().take(shown).map(line_width).fold(visible, f32::max);
    let surface = rgb(theme::palette().surface);
    let offset = props.scroll.offset().x;
    let max = props.scroll.max_offset().x;
    let at_end = max > px(0.0) && offset <= -max;
    let fade = (width > visible && !at_end).then(|| {
        div().absolute().top_0().right_0().h_full().w(px(theme::CANVAS_DIFF_FADE_PX)).bg(
            linear_gradient(
                theme::CANVAS_DIFF_FADE_ANGLE_DEG,
                linear_color_stop(Hsla::from(surface).opacity(0.0), 0.0),
                linear_color_stop(surface, 1.0),
            ),
        )
    });
    let rows = lines.iter().take(shown).map(|line| {
        div().flex_none().h(px(theme::DIFF_ROW_HEIGHT_PX)).flex().child(diff_line(
            &[line.new_lineno.or(line.old_lineno)],
            Some(line.origin),
            false,
            SharedString::from(line.content.trim_end_matches(['\r', '\n']).to_owned()),
            &emphasis,
        ))
    });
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
                        .h(px(shown as f32 * theme::DIFF_ROW_HEIGHT_PX))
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

fn body(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let node = props.node;
    let far = props.level == DetailLevel::Far && !props.detailed;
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
    if far {
        return div().flex().flex_col().justify_center().flex_1().child(title);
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
            (node.sections > 1)
                .then(|| SharedString::from(copy::constellation_linked(node.sections))),
        )
        .children(props.fold.as_ref().map(fold_chip));
    div()
        .flex()
        .flex_col()
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .flex_1()
        .min_h_0()
        .child(title)
        .child(location)
        .child(footer)
        .children(props.detailed.then(|| diff_block(props)))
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
        .child(progress_bar(props.progress))
}
