use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, Div, MouseButton, SharedString, div, px, rgb};
use review_analysis::WalkUnit;
use shared_types::DiffLine;

use crate::atoms::diff_line;
use crate::copy;
use crate::element_ids::constellation_card_id;
use crate::model::{
    DetailLevel, Emphasis, FoldView, NEAR_DIFF_LINES, NodeProgress, Rect, syntax_language,
};
use crate::theme;

pub struct CardFold {
    pub view: FoldView,
    pub on_toggle: Rc<dyn Fn(&mut App)>,
}

pub struct ConstellationCard<'a> {
    pub index: usize,
    pub node: &'a WalkUnit,
    pub level: DetailLevel,
    pub progress: Option<NodeProgress>,
    pub selected: bool,
    pub rect: Rect,
    pub fold: Option<CardFold>,
    pub lines: Option<&'a [DiffLine]>,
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

fn diff_block(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let node = props.node;
    let block = div().flex().flex_col().flex_1().min_h_0().overflow_hidden();
    let Some(lines) = props.lines else {
        return block.child(caption(copy::CONSTELLATION_DIFF_UNAVAILABLE.to_owned()));
    };
    let emphasis = Emphasis { language: syntax_language(&node.path), changed: None };
    let rows = lines.iter().take(NEAR_DIFF_LINES).map(|line| {
        div().flex_none().h(px(theme::DIFF_ROW_HEIGHT_PX)).flex().child(diff_line(
            &[line.new_lineno.or(line.old_lineno)],
            Some(line.origin),
            false,
            SharedString::from(line.content.trim_end_matches(['\r', '\n']).to_owned()),
            &emphasis,
        ))
    });
    let hidden = lines.len().saturating_sub(NEAR_DIFF_LINES);
    block
        .bg(rgb(palette.surface))
        .children(rows)
        .children((hidden > 0).then(|| caption(copy::constellation_more_lines(hidden))))
}

fn caption(text: String) -> Div {
    div()
        .flex_none()
        .text_xs()
        .text_color(rgb(theme::palette().text_faint))
        .child(SharedString::from(text))
}

fn fold_chip(fold: &CardFold) -> Div {
    let toggle = Rc::clone(&fold.on_toggle);
    let label = if fold.view.expanded {
        copy::CONSTELLATION_FOLD_OPEN.to_owned()
    } else {
        copy::constellation_fold_closed(fold.view.hidden)
    };
    div()
        .text_xs()
        .text_color(rgb(theme::palette().accent))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            toggle(cx);
            cx.stop_propagation();
        })
        .child(SharedString::from(label))
}

fn body(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let node = props.node;
    let far = props.level == DetailLevel::Far;
    let title = div()
        .min_w_0()
        .line_clamp(theme::CANVAS_TITLE_MAX_LINES)
        .when(far, |title| title.text_xs())
        .when(!far, |title| title.text_sm())
        .text_color(rgb(palette.text))
        .child(SharedString::from(copy::constellation_step_title(node.step, &node.title)));
    if far {
        return div().flex().flex_col().justify_center().flex_1().child(title);
    }
    let location = div()
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(rgb(palette.text_faint))
        .child(SharedString::from(copy::constellation_location(&node.path, node.lines)));
    let footer = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .text_xs()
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
        .children((props.level == DetailLevel::Near).then(|| diff_block(props)))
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
        .border_1()
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .child(
            div().flex().flex_1().min_h_0().p(px(theme::CANVAS_CARD_PADDING_PX)).child(body(props)),
        )
        .child(progress_bar(props.progress))
}
