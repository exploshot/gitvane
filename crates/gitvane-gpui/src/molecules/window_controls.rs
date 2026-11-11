use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Stateful, Window, div, px, rgb, transparent_black};

use crate::atoms::{IconName, icon, pressable, text_tooltip};
use crate::copy;
use crate::element_ids::{WINDOW_CLOSE_ID, WINDOW_MAXIMIZE_ID, WINDOW_MINIMIZE_ID};
use crate::model::WindowControlAction;
use crate::theme;

pub type WindowControlHandler = Rc<dyn Fn(WindowControlAction, &mut Window, &mut App)>;

fn control(
    id: &'static str,
    name: IconName,
    label: &'static str,
    action: WindowControlAction,
    on_control: &WindowControlHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let on_control = Rc::clone(on_control);
    pressable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(theme::WINDOW_CONTROL_WIDTH_PX))
            .h_full()
            .rounded(px(theme::WINDOW_CONTROL_RADIUS_PX))
            .border(px(theme::WINDOW_CONTROL_OUTLINE_PX))
            .border_color(transparent_black())
            .child(icon(name, palette.text)),
        id,
        true,
        move |_, window, cx| on_control(action, window, cx),
    )
    .debug_selector(move || id.to_owned())
    .tooltip(text_tooltip(label))
    .hover(|hover| hover.bg(rgb(palette.surface_raised)).border_color(rgb(palette.accent)))
}

pub fn window_controls(maximized: bool, on_control: &WindowControlHandler) -> Div {
    let (maximize_icon, maximize_label) = if maximized {
        (IconName::Maximize2, copy::WINDOW_RESTORE)
    } else {
        (IconName::Minimize2, copy::WINDOW_MAXIMIZE)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .self_stretch()
        .child(control(
            WINDOW_MINIMIZE_ID,
            IconName::Minimize2,
            copy::WINDOW_MINIMIZE,
            WindowControlAction::Minimize,
            on_control,
        ))
        .child(control(
            WINDOW_MAXIMIZE_ID,
            maximize_icon,
            maximize_label,
            WindowControlAction::ToggleMaximize,
            on_control,
        ))
        .child(control(
            WINDOW_CLOSE_ID,
            IconName::X,
            copy::WINDOW_CLOSE,
            WindowControlAction::Close,
            on_control,
        ))
}

pub fn perform_window_control(action: WindowControlAction, window: &mut Window) {
    match action {
        WindowControlAction::Minimize => window.minimize_window(),
        WindowControlAction::ToggleMaximize => window.zoom_window(),
        WindowControlAction::Close => window.remove_window(),
    }
}
