use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Hsla, SharedString, Window, div, px, rgb, transparent_black};

use crate::atoms::{
    BadgeTone, IconName, badge, icon, icon_badge, pressable, status_dot, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    TAB_CLOSE_ID, TAB_HEALTH_SELECTOR, TAB_LOCAL_SELECTOR, TAB_REMOTE_HOST_SELECTOR,
};
use crate::model::{RemoteHealth, TabStatus};
use crate::theme;

const GROUP: &str = "workspace-tab";

pub struct WorkspaceTab {
    pub id: &'static str,
    pub icon: IconName,
    pub label: SharedString,
    pub current: bool,
    pub status: Option<TabStatus>,
}

fn health_color(health: RemoteHealth) -> u32 {
    let palette = theme::palette();
    match health {
        RemoteHealth::Connected => palette.success,
        RemoteHealth::Syncing | RemoteHealth::Reconnecting => palette.warning,
        RemoteHealth::Disconnected => palette.danger,
    }
}

fn status_pills(status: TabStatus) -> Div {
    let pills = div().flex().flex_none().items_center().gap(px(theme::TAB_STATUS_GAP_PX));
    match status {
        TabStatus::Local => pills.child(
            div()
                .debug_selector(|| TAB_LOCAL_SELECTOR.to_owned())
                .child(badge(copy::TAB_LOCAL, BadgeTone::Neutral)),
        ),
        TabStatus::Remote { host, health } => pills
            .min_w_0()
            .max_w(px(theme::TAB_REMOTE_STATUS_MAX_WIDTH_PX))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .debug_selector(|| TAB_REMOTE_HOST_SELECTOR.to_owned())
                    .child(icon_badge(IconName::Server, host, BadgeTone::Info)),
            )
            .child(
                div()
                    .id(TAB_HEALTH_SELECTOR)
                    .debug_selector(|| TAB_HEALTH_SELECTOR.to_owned())
                    .tooltip(text_tooltip(health.label()))
                    .child(status_dot(health_color(health))),
            ),
    }
}

pub fn workspace_tab(
    props: WorkspaceTab,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let palette = theme::palette();
    let id = props.id;
    let remote = matches!(props.status, Some(TabStatus::Remote { .. }));
    let close_label = format!("{}{}", copy::TAB_CLOSE_PREFIX, props.label);
    let color = if props.current { palette.text } else { palette.text_secondary };
    let member = pressable(
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(theme::TAB_STATUS_GAP_PX))
            .h_full()
            .px_2()
            .text_size(px(theme::TAB_TEXT_PX))
            .text_color(rgb(color))
            .child(icon(props.icon, color))
            .child(div().min_w_0().truncate().child(props.label)),
        props.id,
        true,
        on_select,
    )
    .debug_selector(move || id.to_owned());
    div()
        .group(GROUP)
        .flex()
        .flex_1()
        .items_center()
        .h(px(theme::CHROME_BUTTON_PX))
        .min_w(px(if remote { theme::TAB_REMOTE_WIDTH_PX } else { theme::TAB_MIN_WIDTH_PX }))
        .max_w(px(if remote { theme::TAB_REMOTE_WIDTH_PX } else { theme::TAB_MAX_WIDTH_PX }))
        .rounded(px(theme::CHROME_RADIUS_PX))
        .border_1()
        .border_color(if props.current {
            Hsla::from(rgb(palette.border))
        } else {
            transparent_black()
        })
        .bg(rgb(if props.current { palette.surface_raised } else { palette.surface }))
        .when(!props.current, |tab| {
            tab.group_hover(GROUP, |hover| hover.bg(rgb(palette.surface_raised)))
        })
        .child(member)
        .when_some(props.status, |tab, status| {
            tab.child(status_pills(status)).child(
                pressable(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(theme::TAB_CLOSE_PX))
                        .mr_1()
                        .rounded(px(theme::CHROME_RADIUS_PX))
                        .opacity(if props.current {
                            theme::TAB_CLOSE_VISIBLE_OPACITY
                        } else {
                            theme::TAB_CLOSE_HIDDEN_OPACITY
                        })
                        .child(icon(IconName::X, color)),
                    TAB_CLOSE_ID,
                    true,
                    on_close,
                )
                .group_hover(GROUP, |hover| hover.opacity(theme::TAB_CLOSE_VISIBLE_OPACITY))
                .tooltip(text_tooltip(close_label))
                .debug_selector(|| TAB_CLOSE_ID.to_owned()),
            )
        })
}
