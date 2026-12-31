use gpui::prelude::*;
use gpui::{Div, Hsla, div, px, rgb};
use texts::Caption;

use crate::atoms::{AvatarSource, BadgeTone, avatar, soft_badge};
use crate::copy;
use crate::element_ids::blame_cell_id;
use crate::model::BlameCommit;
use crate::molecules::{IssueHover, keyed_hover};
use crate::theme;
use gpui_base::h_flex;

pub enum BlameCell<'a> {
    Blank,
    Chip,
    Line {
        commit: &'a BlameCommit,
        first: bool,
        highlighted: bool,
        line: usize,
        hover: &'a IssueHover,
        picture: Option<AvatarSource>,
    },
}

fn accent(opacity: f32) -> Hsla {
    Hsla::from(rgb(theme::palette().accent)).opacity(opacity)
}

fn annotation(commit: &BlameCommit, picture: Option<AvatarSource>) -> Div {
    let palette = theme::palette();
    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(theme::SPACE_6_PX))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .child(
            div()
                .flex_none()
                .truncate()
                .w(px(theme::BLAME_SHA_WIDTH_PX))
                .child(commit.short.clone())
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(palette.accent)),
        )
        .child(avatar(commit.initials.clone(), theme::BLAME_AVATAR_PX).image(picture))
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

fn shell(chip: Option<Caption>) -> Div {
    h_flex()
        .flex_none()
        .h_full()
        .w(px(theme::BLAME_GUTTER_WIDTH_PX))
        .pr(px(theme::SPACE_6_PX))
        .gap(px(theme::SPACE_6_PX))
        .child(
            h_flex()
                .flex_1()
                .pl(px(theme::BLAME_HEAT_WIDTH_PX))
                .children(chip.map(|label| soft_badge(label, BadgeTone::Accent))),
        )
}

pub fn blame_cell(cell: BlameCell) -> Div {
    match cell {
        BlameCell::Blank => shell(None),
        BlameCell::Chip => shell(Some(copy::BLAME_THIS_COMMIT.into())),
        BlameCell::Line { commit, first, highlighted, line, hover, picture } => {
            let hover = keyed_hover(hover, &commit.sha);
            let body = h_flex()
                .id(blame_cell_id(line))
                .flex_1()
                .h_full()
                .gap(px(theme::SPACE_6_PX))
                .when(highlighted, |cell| cell.bg(accent(theme::BLAME_HIGHLIGHT_OPACITY)))
                .on_hover(hover)
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .w(px(theme::BLAME_HEAT_WIDTH_PX))
                        .bg(accent(commit.heat)),
                )
                .when(first, |cell| cell.child(annotation(commit, picture)));
            div().flex_none().h_full().w(px(theme::BLAME_GUTTER_WIDTH_PX)).child(body)
        }
    }
}
