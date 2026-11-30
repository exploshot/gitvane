use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, Hsla, div, px, rgb};

use crate::atoms::{BadgeTone, avatar, soft_badge};
use crate::copy;
use crate::element_ids::blame_cell_id;
use crate::model::BlameCommit;
use crate::molecules::IssueHover;
use crate::theme;

pub enum BlameCell<'a> {
    Blank,
    Chip,
    Line {
        commit: &'a BlameCommit,
        first: bool,
        highlighted: bool,
        line: usize,
        hover: &'a IssueHover,
    },
}

fn annotation(commit: &BlameCommit) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(theme::BLAME_GAP_PX))
        .text_size(px(theme::BLAME_TEXT_PX))
        .child(
            div()
                .flex_none()
                .truncate()
                .w(px(theme::BLAME_SHA_WIDTH_PX))
                .child(commit.short.clone())
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(palette.accent)),
        )
        .child(avatar(commit.initials.clone(), theme::BLAME_AVATAR_PX))
        .child(div().flex_1().min_w_0().truncate().child(commit.author.clone()))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .font_features(theme::tabular_figures())
                .text_color(rgb(palette.text_muted))
                .child(commit.age.clone()),
        )
}

fn shell(chip: Option<&'static str>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h_full()
        .w(px(theme::BLAME_GUTTER_WIDTH_PX))
        .pr(px(theme::BLAME_PADDING_RIGHT_PX))
        .gap(px(theme::BLAME_GAP_PX))
        .child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .pl(px(theme::BLAME_HEAT_WIDTH_PX))
                .children(chip.map(|label| soft_badge(label, BadgeTone::Accent))),
        )
}

pub fn blame_cell(cell: BlameCell) -> Div {
    match cell {
        BlameCell::Blank => shell(None),
        BlameCell::Chip => shell(Some(copy::BLAME_THIS_COMMIT)),
        BlameCell::Line { commit, first, highlighted, line, hover } => {
            let sha = commit.sha.clone();
            let hover = Rc::clone(hover);
            let body = div()
                .id(blame_cell_id(line))
                .flex()
                .flex_1()
                .items_center()
                .h_full()
                .gap(px(theme::BLAME_GAP_PX))
                .when(highlighted, |cell| {
                    cell.bg(Hsla::from(rgb(theme::palette().accent))
                        .opacity(theme::BLAME_HIGHLIGHT_OPACITY))
                })
                .on_hover(move |entered, window, cx| {
                    hover(&sha, *entered, window.mouse_position(), cx)
                })
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .w(px(theme::BLAME_HEAT_WIDTH_PX))
                        .bg(Hsla::from(rgb(theme::palette().accent)).opacity(commit.heat)),
                )
                .when(first, |cell| cell.child(annotation(commit)));
            div().flex_none().h_full().w(px(theme::BLAME_GUTTER_WIDTH_PX)).child(body)
        }
    }
}
