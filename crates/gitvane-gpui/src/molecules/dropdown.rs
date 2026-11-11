use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Div, MouseDownEvent, Window, anchored, deferred, div, point, px,
};

use crate::theme;

pub fn dropdown_host(
    trigger: impl IntoElement,
    panel: Option<AnyElement>,
    width_px: f32,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let open = panel.is_some();
    let popover = panel.map(|panel| {
        deferred(
            anchored()
                .anchor(Anchor::TopLeft)
                .offset(point(px(0.), px(theme::MENU_GAP_PX)))
                .snap_to_window()
                .child(div().occlude().w(px(width_px)).child(panel)),
        )
        .with_priority(1)
    });
    div()
        .relative()
        .flex_none()
        .when(open, |host| host.on_mouse_down_out(on_dismiss))
        .child(trigger)
        .children(popover.map(|popover| div().absolute().left_0().bottom_0().child(popover)))
}

pub fn dropdown_panel(rows: impl IntoIterator<Item = impl IntoElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .py_1()
        .rounded(px(theme::CHROME_RADIUS_PX))
        .border_1()
        .border_color(gpui::rgb(theme::palette().border))
        .bg(gpui::rgb(theme::palette().surface_raised))
        .children(rows)
        .into_any_element()
}
