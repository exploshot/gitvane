use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, Hsla, MouseButton, MouseDownEvent, SharedString, Window, div, px, rgb,
    transparent_black,
};

use crate::atoms::{
    BadgeTone, IconName, badge, icon, icon_badge, pressable, status_dot, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    tab_close_id, tab_local_selector, tab_remote_health_selector, tab_remote_host_selector,
    tab_restoring_selector, tab_unavailable_selector,
};
use crate::model::{RemoteHealth, TabStatus};
use crate::theme;

const GROUP: &str = "workspace-tab";

#[derive(Clone)]
pub struct TabRepository {
    pub index: usize,
    pub status: TabStatus,
}

pub struct WorkspaceTab {
    pub id: SharedString,
    pub icon: IconName,
    pub label: SharedString,
    pub current: bool,
    pub repository: Option<TabRepository>,
    pub offset_px: f32,
}

fn status_pills(index: usize, status: TabStatus) -> Div {
    let pills = div().flex().flex_none().items_center().gap(px(theme::TAB_STATUS_GAP_PX));
    match status {
        TabStatus::Local => pills.child(
            div()
                .debug_selector(move || tab_local_selector(index))
                .child(badge(copy::TAB_LOCAL, BadgeTone::Neutral)),
        ),
        TabStatus::Remote { host, health } => {
            let (tone, label) = match health {
                RemoteHealth::Connected => (BadgeTone::Success, copy::TAB_HEALTH_CONNECTED),
                RemoteHealth::Reconnecting => (BadgeTone::Warning, copy::TAB_HEALTH_RECONNECTING),
                RemoteHealth::Disconnected => (BadgeTone::Danger, copy::TAB_HEALTH_DISCONNECTED),
            };
            let selector = tab_remote_health_selector(index);
            pills
                .min_w_0()
                .max_w(px(theme::TAB_REMOTE_STATUS_MAX_WIDTH_PX))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .debug_selector(move || tab_remote_host_selector(index))
                        .child(icon_badge(IconName::Server, host, BadgeTone::Info)),
                )
                .child(
                    status_dot(tone.color())
                        .flex_none()
                        .id(selector.clone())
                        .debug_selector(move || selector.clone())
                        .tooltip(text_tooltip(label)),
                )
        }
        TabStatus::Restoring => pills.child(
            div()
                .debug_selector(move || tab_restoring_selector(index))
                .child(badge(copy::TAB_RESTORING, BadgeTone::Info)),
        ),
        TabStatus::Unavailable => pills.child(
            div()
                .debug_selector(move || tab_unavailable_selector(index))
                .child(badge(copy::TAB_UNAVAILABLE, BadgeTone::Warning)),
        ),
        TabStatus::Unresolved => pills,
    }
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
    let (min_width, max_width) =
        match props.repository.as_ref().map(|repository| &repository.status) {
            Some(TabStatus::Remote { .. }) => {
                (theme::TAB_REMOTE_WIDTH_PX, theme::TAB_REMOTE_WIDTH_PX)
            }
            _ => (theme::TAB_MIN_WIDTH_PX, theme::TAB_MAX_WIDTH_PX),
        };
    let unavailable = matches!(
        props.repository.as_ref().map(|repository| &repository.status),
        Some(TabStatus::Unavailable)
    );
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
        id,
        true,
        on_select,
    )
    .when(unavailable, |member| member.opacity(theme::DISABLED_OPACITY))
    .debug_selector(move || selector.clone());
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
        .h(px(theme::CHROME_BUTTON_PX))
        .min_w(px(min_width))
        .max_w(px(max_width))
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
        .when_some(props.repository, |tab, repository| {
            let close_id = tab_close_id(repository.index);
            let close_selector = close_id.to_string();
            tab.child(status_pills(repository.index, repository.status)).child(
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
                    close_id,
                    true,
                    on_close,
                )
                .group_hover(GROUP, |hover| hover.opacity(theme::TAB_CLOSE_VISIBLE_OPACITY))
                .tooltip(text_tooltip(close_label))
                .debug_selector(move || close_selector.clone()),
            )
        })
}
