use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, pressable};
use crate::copy;
use crate::element_ids::{
    FOOTER_BRANCH_SELECTOR, FOOTER_CHANGES_SELECTOR, FOOTER_DETACHED_SELECTOR,
    FOOTER_REVIEW_SELECTOR, FOOTER_SHORTCUTS_ID, FOOTER_UNAVAILABLE_SELECTOR,
};
use crate::model::{FooterBranch, FooterHead};
use crate::molecules::{ahead_behind, identified_branch_chip};
use crate::theme;

pub struct StatusBarState {
    pub repository: SharedString,
    pub review: Option<SharedString>,
    pub branch: Option<FooterBranch>,
    pub unavailable: bool,
    pub messages: AnyElement,
}

pub struct FooterWidgets {
    pub jobs: Option<Div>,
    pub profile_writer: Option<Stateful<Div>>,
    pub engine_metrics: Option<Stateful<Div>>,
    pub terminal_toggle: Option<Stateful<Div>>,
    pub update: Option<Stateful<Div>>,
    pub shortcuts_label: Option<SharedString>,
    pub open_shortcuts: ClickHandler,
}

pub fn repository_label(current: Option<&str>) -> SharedString {
    match current {
        Some(label) => SharedString::from(label.to_owned()),
        None => SharedString::from(copy::COMMON_NO_REPOSITORY_OPEN),
    }
}

fn unnamed_head(label: &'static str) -> AnyElement {
    div().debug_selector(|| FOOTER_DETACHED_SELECTOR.to_owned()).child(label).into_any_element()
}

fn branch_location(branch: &FooterBranch) -> Div {
    let head = match &branch.head {
        FooterHead::Branch(name, color) => {
            identified_branch_chip(FOOTER_BRANCH_SELECTOR.to_owned(), (name.clone(), *color))
                .into_any_element()
        }
        FooterHead::Detached => unnamed_head(copy::DETACHED_HEAD.as_str()),
        FooterHead::Jujutsu => unnamed_head(copy::JUJUTSU_HEAD.as_str()),
        FooterHead::Lore => unnamed_head(copy::LORE_HEAD.as_str()),
    };
    layout::inline(px(theme::SPACE_14_PX))
        .min_w_0()
        .truncate()
        .child(head)
        .child(ahead_behind(branch))
        .children(branch.diverged().then(|| {
            div()
                .debug_selector(|| FOOTER_CHANGES_SELECTOR.to_owned())
                .truncate()
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(theme::palette().warning))
                .child(copy::change_count(branch.changes))
        }))
}

pub fn status_bar(state: StatusBarState, widgets: FooterWidgets) -> Div {
    let shortcuts_label = match &widgets.shortcuts_label {
        Some(chord) => SharedString::from(format!("{chord} {}", copy::COMMON_SHORTCUTS)),
        None => SharedString::from(copy::COMMON_SHORTCUTS),
    };
    let location = match (state.review, state.unavailable, state.branch) {
        (Some(review), _, _) => {
            div().debug_selector(|| FOOTER_REVIEW_SELECTOR.to_owned()).truncate().child(review)
        }
        (None, true, _) => {
            div().debug_selector(|| FOOTER_UNAVAILABLE_SELECTOR.to_owned()).truncate()
        }
        (None, false, Some(branch)) => branch_location(&branch),
        (None, false, None) => {
            div().truncate().font_family(theme::MONO_FONT_FAMILY).child(state.repository)
        }
    };
    let shortcuts = pressable(
        div().debug_selector(|| FOOTER_SHORTCUTS_ID.to_owned()).flex_none(),
        FOOTER_SHORTCUTS_ID,
        Some(widgets.open_shortcuts),
    )
    .font_family(theme::MONO_FONT_FAMILY)
    .hover(|hover| hover.text_color(rgb(theme::palette().text)))
    .child(shortcuts_label);
    layout::inline(px(theme::SPACE_14_PX))
        .flex_none()
        .h(px(theme::STATUS_BAR_HEIGHT_PX))
        .px(px(theme::palette().status_bar_padding_x_px))
        .overflow_hidden()
        .whitespace_nowrap()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().panel_background))
        .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
        .text_color(rgb(theme::palette().text_muted))
        .child(location)
        .children(widgets.jobs)
        .child(state.messages)
        .children(widgets.profile_writer)
        .children(widgets.engine_metrics)
        .children(widgets.terminal_toggle)
        .children(widgets.update)
        .child(layout::flexible())
        .child(div().font_family(theme::MONO_FONT_FAMILY).child(symbols::ENCODING))
        .child(shortcuts)
}
