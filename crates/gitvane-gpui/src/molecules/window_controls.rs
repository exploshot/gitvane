use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{App, Decorations, Div, MouseButton, MouseDownEvent, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, TooltipExt, icon, press, pressable};
use crate::copy;
use crate::element_ids::{WINDOW_CLOSE_ID, WINDOW_MAXIMIZE_ID, WINDOW_MINIMIZE_ID};
use crate::model::WindowControlAction;
use crate::quit::QuitApplication;
use crate::theme;

pub type WindowControlHandler = Rc<dyn Fn(WindowControlAction, &mut Window, &mut App)>;

fn control(
    id: &'static str,
    name: IconName,
    label: Caption,
    action: WindowControlAction,
    danger: bool,
    on_control: &WindowControlHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let on_control = Rc::clone(on_control);
    let hover_bg = if danger { palette.danger_soft.rgba() } else { rgb(palette.wash_hover) };
    pressable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(theme::WINDOW_CONTROL_WIDTH_PX))
            .h_full()
            .bg(rgb(palette.surface_raised))
            .child(icon(name, palette.text)),
        id,
        press(move |_, window, cx| on_control(action, window, cx)),
    )
    .debug_selector(move || id.to_owned())
    .hint(label)
    .hover(move |hover| hover.bg(hover_bg))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlSpec {
    pub id: &'static str,
    pub icon: IconName,
    pub label: Caption,
    pub action: WindowControlAction,
}

pub fn control_specs(decorations: Decorations, maximized: bool) -> Vec<ControlSpec> {
    let (maximize_icon, maximize_label) = if maximized {
        (IconName::Copy, Caption::from(copy::WINDOW_RESTORE))
    } else {
        (IconName::Square, Caption::from(copy::WINDOW_MAXIMIZE))
    };
    match decorations {
        Decorations::Server => Vec::new(),
        Decorations::Client { .. } => vec![
            ControlSpec {
                id: WINDOW_MINIMIZE_ID,
                icon: IconName::Minus,
                label: copy::WINDOW_MINIMIZE.into(),
                action: WindowControlAction::Minimize,
            },
            ControlSpec {
                id: WINDOW_MAXIMIZE_ID,
                icon: maximize_icon,
                label: maximize_label,
                action: WindowControlAction::ToggleMaximize,
            },
            ControlSpec {
                id: WINDOW_CLOSE_ID,
                icon: IconName::X,
                label: copy::WINDOW_CLOSE.into(),
                action: WindowControlAction::Close,
            },
        ],
    }
}

pub fn window_controls(
    decorations: Decorations,
    maximized: bool,
    on_control: &WindowControlHandler,
) -> Option<Div> {
    let specs = control_specs(decorations, maximized);
    let palette = theme::palette();
    (!specs.is_empty()).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .self_stretch()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .overflow_hidden()
            .rounded(px(theme::RADIUS_SM_PX))
            .border(px(theme::PANEL_BORDER_PX))
            .border_color(rgb(palette.border))
            .children(specs.into_iter().map(|spec| {
                let danger = spec.id == WINDOW_CLOSE_ID;
                control(spec.id, spec.icon, spec.label, spec.action, danger, on_control)
            }))
    })
}

pub fn window_drag_exempt<E: InteractiveElement + IntoElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub fn title_bar_press(event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    if event.click_count == 2 {
        perform_window_control(WindowControlAction::ToggleMaximize, window, cx)
    } else {
        window.start_window_move()
    }
}

pub fn perform_window_control(action: WindowControlAction, window: &mut Window, cx: &mut App) {
    match action {
        WindowControlAction::Minimize => window.minimize_window(),
        WindowControlAction::ToggleMaximize => window.zoom_window(),
        WindowControlAction::Close if cx.is_action_available(&QuitApplication) => {
            window.dispatch_action(Box::new(QuitApplication), cx)
        }
        WindowControlAction::Close => window.remove_window(),
    }
}
