use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon, icon_sized, muted_text};
use crate::copy;
use crate::element_ids::AGENT_RUNS_EMPTY_SELECTOR;
use crate::theme;
use texts::Caption;

pub fn empty_state(
    line: impl Into<SharedString>,
    detail: Option<Caption>,
    selector: impl Into<String>,
) -> Div {
    let selector = selector.into();
    layout::column(layout::COMPACT)
        .debug_selector(move || selector.clone())
        .py_4()
        .child(div().child(line.into()))
        .children(detail.map(muted_text))
}

pub fn padded_empty_state(
    line: impl Into<SharedString>,
    detail: Option<Caption>,
    selector: &'static str,
) -> AnyElement {
    empty_state(line, detail, selector).p_3().into_any_element()
}

pub fn centred_notice_state(
    line: impl Into<SharedString>,
    detail: Option<SharedString>,
    selector: impl Into<String>,
) -> Div {
    empty_state(line, None, selector).items_center().text_center().children(detail.map(muted_text))
}

pub fn centred_empty_state(
    name: IconName,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    selector: &'static str,
) -> Div {
    layout::column(layout::LOOSE)
        .debug_selector(move || selector.to_owned())
        .items_center()
        .justify_center()
        .p_6()
        .child(icon_sized(name, IconSize::Card, theme::palette().text_muted))
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(muted_text(detail))
}

pub fn searched_empty_state(line: impl Into<SharedString>, selector: &'static str) -> Div {
    layout::inline(layout::NORMAL)
        .debug_selector(move || selector.to_owned())
        .py_4()
        .justify_center()
        .child(icon(IconName::Search, theme::palette().text_muted))
        .child(div().child(line.into()))
}

pub fn icon_empty_state(
    name: IconName,
    line: impl Into<SharedString>,
    selector: &'static str,
) -> Div {
    let palette = theme::palette();
    layout::row(px(theme::SPACE_12_PX))
        .debug_selector(move || selector.to_owned())
        .items_start()
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_12_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
        .text_color(rgb(palette.text_secondary))
        .child(icon_sized(name, IconSize::Row, palette.text_muted))
        .child(layout::flexible().child(line.into()))
}

pub fn agent_no_repository(
    reason: workspace_runtime::agent_runs::AgentRunsUnavailableReason,
) -> Div {
    use workspace_runtime::agent_runs::AgentRunsUnavailableReason;
    let (title, detail) = match reason {
        AgentRunsUnavailableReason::NoRepository => {
            (copy::COMMON_NO_REPOSITORY_OPEN, copy::COMMON_OPEN_A_REPOSITORY_TO_SEE_ITS)
        }
        AgentRunsUnavailableReason::RemoteRepository => {
            (copy::AGENT_RUNS_REMOTE_UNAVAILABLE_TITLE, copy::AGENT_RUNS_REMOTE_UNAVAILABLE)
        }
    };
    centred_empty_state(IconName::FolderGit2, title, detail, AGENT_RUNS_EMPTY_SELECTOR)
}
