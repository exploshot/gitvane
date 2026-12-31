use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{App, Div, FocusHandle, MouseDownEvent, SharedString, Window, div};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, focus_ring, icon, icon_button, press};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row, open_on_arrows};
use crate::theme;
use gpui_base::v_flex;

pub struct OverflowItem {
    pub id: SharedString,
    pub label: SharedString,
    pub selected: Option<String>,
    pub on_click: ClickHandler,
}

pub struct OverflowMenu {
    pub trigger_id: &'static str,
    pub tooltip: Caption,
    pub items: Vec<OverflowItem>,
    pub open: bool,
    pub focus: Option<FocusHandle>,
}

fn row(item: OverflowItem) -> Div {
    let OverflowItem { id, label, selected, on_click } = item;
    let selector = id.to_string();
    div()
        .flex()
        .items_center()
        .debug_selector(move || selector.clone())
        .child(div().flex_1().child(menu_row(id, label, false, Some(on_click))))
        .children(selected.map(|selector| {
            div()
                .flex_none()
                .pr_3()
                .debug_selector(move || selector.clone())
                .child(icon(IconName::Check, theme::palette().accent))
        }))
}

pub fn overflow_menu(
    menu: OverflowMenu,
    on_toggle: ClickHandler,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Option<Div> {
    let OverflowMenu { trigger_id, tooltip, items, open, focus } = menu;
    if items.is_empty() {
        return None;
    }
    let panel = open.then(|| v_flex().children(items.into_iter().map(row)).into_any_element());
    let on_toggle = Rc::new(on_toggle);
    let toggle = Rc::clone(&on_toggle);
    let trigger = icon_button(
        trigger_id,
        IconName::Ellipsis,
        tooltip,
        IconButtonKind::Chrome,
        press(move |event, window, cx| toggle(event, window, cx)),
    );
    let trigger =
        open_on_arrows(trigger, open, move |event, window, cx| on_toggle(event, window, cx));
    let trigger = match focus {
        Some(handle) => focus_ring(trigger, &handle),
        None => trigger,
    };
    Some(dropdown_host(
        trigger_id,
        trigger,
        panel,
        theme::TAB_MENU_WIDTH_PX,
        DropdownAlign::Start,
        on_dismiss,
    ))
}
