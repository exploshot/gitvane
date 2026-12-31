use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, Hsla, MouseButton, MouseDownEvent, Role, SharedString, Stateful, Window,
    div, px, rgb, transparent_black,
};

use crate::atoms::{
    BadgeTone, IconName, TooltipExt, badge, health_dot, icon, icon_badge, named, press, pressable,
};
use crate::copy;
use crate::element_ids::{
    tab_agents_selector, tab_close_id, tab_local_selector, tab_remote_health_selector,
    tab_remote_host_selector, tab_restoring_selector, tab_unavailable_selector,
};
use crate::model::{RemoteHealth, TabStatus};
use crate::theme;

const GROUP: &str = "workspace-tab";

#[derive(Clone)]
pub struct TabRepository {
    pub index: usize,
    pub status: TabStatus,
    pub agents: usize,
}

pub struct WorkspaceTab {
    pub id: SharedString,
    pub icon: IconName,
    pub label: SharedString,
    pub current: bool,
    pub repository: TabRepository,
    pub offset_px: f32,
    pub width_px: f32,
}

fn status_badge(selector: String, label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    div().debug_selector(move || selector.clone()).child(badge(label, tone))
}

fn status_pills(index: usize, status: TabStatus) -> Div {
    let pills = layout::inline(px(theme::SPACE_6_PX)).flex_shrink_1().min_w_0().overflow_hidden();
    match status {
        TabStatus::Local => pills.child(status_badge(
            tab_local_selector(index),
            copy::TAB_LOCAL,
            BadgeTone::Neutral,
        )),
        TabStatus::Remote { host, health } => {
            let (tone, label) = match health {
                RemoteHealth::Connected => (BadgeTone::Success, copy::TAB_HEALTH_CONNECTED),
                RemoteHealth::Reconnecting => (BadgeTone::Warning, copy::TAB_HEALTH_RECONNECTING),
                RemoteHealth::Disconnected => (BadgeTone::Danger, copy::TAB_HEALTH_DISCONNECTED),
                RemoteHealth::NotWatching => (BadgeTone::Warning, copy::TAB_HEALTH_NOT_WATCHING),
            };
            let selector = tab_remote_health_selector(index);
            pills
                .max_w(px(theme::TAB_REMOTE_STATUS_MAX_WIDTH_PX))
                .child(
                    layout::flexible()
                        .debug_selector(move || tab_remote_host_selector(index))
                        .child(icon_badge(IconName::Server, host, BadgeTone::Info)),
                )
                .child(health_dot(tone, label, selector))
        }
        TabStatus::Restoring => pills.child(status_badge(
            tab_restoring_selector(index),
            copy::TAB_RESTORING,
            BadgeTone::Info,
        )),
        TabStatus::Unavailable => pills.child(status_badge(
            tab_unavailable_selector(index),
            copy::TAB_UNAVAILABLE,
            BadgeTone::Warning,
        )),
        TabStatus::Unresolved | TabStatus::Review => pills,
    }
}

fn agent_badge(repository: &TabRepository) -> Stateful<Div> {
    let selector = tab_agents_selector(repository.index);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex_none()
        .mr_1()
        .child(icon_badge(IconName::Bot, repository.agents.to_string(), BadgeTone::Accent))
        .hint(copy::tab_agents_running(repository.agents))
}

pub fn workspace_tab(
    props: WorkspaceTab,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let palette = theme::palette();
    let id = props.id;
    let selector = id.to_string();
    let status = &props.repository.status;
    let max_width = match status {
        TabStatus::Remote { .. } => theme::TAB_REMOTE_WIDTH_PX,
        _ => theme::TAB_MAX_WIDTH_PX,
    };
    let unavailable = matches!(status, TabStatus::Unavailable);
    let close_label = format!("{}{}", copy::TAB_CLOSE_PREFIX, props.label);
    let tab_hint = props.label.clone();
    let show_label = props.width_px >= theme::TAB_LABEL_COLLAPSE_WIDTH_PX;
    let show_pills = props.width_px >= theme::TAB_PILLS_COLLAPSE_WIDTH_PX;
    let color = if props.current { palette.text } else { palette.text_secondary };
    let member = named(
        pressable(
            layout::flexible()
                .flex()
                .items_center()
                .when(!show_label, |member| member.justify_center())
                .gap(px(theme::SPACE_6_PX))
                .h_full()
                .px_2()
                .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
                .text_color(rgb(color))
                .child(icon(props.icon, color))
                .when(show_label, |member| {
                    member
                        .min_w(px(theme::TAB_LABEL_MIN_WIDTH_PX))
                        .child(div().min_w_0().truncate().child(props.label))
                }),
            id,
            press(on_select),
        ),
        Role::Tab,
        tab_hint.clone(),
    )
    .aria_selected(props.current)
    .when(unavailable, |member| member.opacity(theme::DISABLED_OPACITY))
    .debug_selector(move || selector.clone())
    .hint(tab_hint);
    let repository = props.repository;
    let close_id = tab_close_id(repository.index);
    let close_selector = close_id.to_string();
    let agents = (repository.agents > 0).then(|| agent_badge(&repository));
    div()
        .group(GROUP)
        .relative()
        .left(px(props.offset_px))
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            on_press(event, window, cx)
        })
        .flex()
        .flex_1()
        .items_center()
        .h(px(theme::sized(theme::CONTROL_H_LG_PX)))
        .min_w(px(theme::TAB_MIN_WIDTH_PX))
        .max_w(px(max_width))
        .rounded(px(theme::RADIUS_FULL_PX))
        .border_1()
        .border_color(if props.current {
            Hsla::from(rgb(palette.border))
        } else {
            transparent_black()
        })
        .bg(if props.current { palette.accent_bg.rgba() } else { rgb(palette.surface) })
        .when(!props.current, |tab| {
            tab.group_hover(GROUP, |hover| hover.bg(rgb(palette.wash_hover)))
        })
        .child(member)
        .when(show_pills, |tab| {
            tab.children(agents).child(status_pills(repository.index, repository.status))
        })
        .child(
            named(
                pressable(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(theme::sized(theme::CONTROL_H_SM_PX)))
                        .mr_1()
                        .rounded(px(theme::RADIUS_MD_PX))
                        .opacity(if props.current {
                            theme::REVEAL_VISIBLE_OPACITY
                        } else {
                            theme::REVEAL_HIDDEN_OPACITY
                        })
                        .child(icon(IconName::X, color)),
                    close_id,
                    press(on_close),
                ),
                Role::Button,
                close_label.clone(),
            )
            .group_hover(GROUP, |hover| hover.opacity(theme::REVEAL_VISIBLE_OPACITY))
            .hint(close_label)
            .debug_selector(move || close_selector.clone()),
        )
}
