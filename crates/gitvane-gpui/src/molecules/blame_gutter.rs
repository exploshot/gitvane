use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Hsla, Pixels, Point, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, avatar, badge};
use crate::copy;
use crate::element_ids::blame_cell_id;
use crate::model::BlameCommit;
use crate::theme;

pub type BlameHover = Rc<dyn Fn(&str, bool, Point<Pixels>, &mut App)>;

pub enum BlameCell<'a> {
    Blank,
    Chip,
    Line {
        commit: &'a BlameCommit,
        first: bool,
        highlighted: bool,
        line: usize,
        hover: &'a BlameHover,
    },
}

fn column(width_px: f32, text: impl Into<SharedString>) -> Div {
    div().flex_none().truncate().w(px(width_px)).child(text.into())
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
            column(theme::BLAME_SHA_WIDTH_PX, commit.short.clone())
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(palette.accent)),
        )
        .child(avatar(commit.initials.clone(), theme::BLAME_AVATAR_PX))
        .child(column(theme::BLAME_AUTHOR_WIDTH_PX, commit.author.clone()))
        .child(
            column(theme::BLAME_AGE_WIDTH_PX, commit.age.clone())
                .text_color(rgb(palette.text_muted)),
        )
}

fn heat_bar(heat: f32) -> Div {
    div()
        .flex_none()
        .h_full()
        .w(px(theme::BLAME_HEAT_WIDTH_PX))
        .bg(Hsla::from(rgb(theme::palette().accent)).opacity(heat))
}

fn shell(content: Div) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h_full()
        .w(px(theme::BLAME_GUTTER_WIDTH_PX))
        .pr(px(theme::BLAME_PADDING_RIGHT_PX))
        .gap(px(theme::BLAME_GAP_PX))
        .child(content)
}

pub fn blame_cell(cell: BlameCell) -> Div {
    match cell {
        BlameCell::Blank => shell(div().flex_1()),
        BlameCell::Chip => shell(
            div()
                .flex_1()
                .pl(px(theme::BLAME_HEAT_WIDTH_PX))
                .child(badge(copy::BLAME_THIS_COMMIT, BadgeTone::Accent)),
        ),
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
                .child(heat_bar(commit.heat))
                .when(first, |cell| cell.child(annotation(commit)));
            div().flex_none().h_full().w(px(theme::BLAME_GUTTER_WIDTH_PX)).child(body)
        }
    }
}
