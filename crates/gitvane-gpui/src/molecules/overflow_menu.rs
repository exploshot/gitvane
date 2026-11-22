use gpui::prelude::*;
use gpui::{App, Div, MouseDownEvent, SharedString, Window, div};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon, icon_button};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row};
use crate::theme;

pub struct OverflowItem {
    pub id: SharedString,
    pub selected_selector: String,
    pub label: SharedString,
    pub selected: bool,
    pub on_click: ClickHandler,
}

pub struct OverflowMenu {
    pub trigger_id: &'static str,
    pub tooltip: &'static str,
    pub items: Vec<OverflowItem>,
    pub open: bool,
}

fn row(item: OverflowItem) -> Div {
    let OverflowItem { id, selected_selector, label, selected, on_click } = item;
    let selector = id.to_string();
    div()
        .flex()
        .items_center()
        .debug_selector(move || selector.clone())
        .child(div().flex_1().child(menu_row(id, label, true, false, on_click)))
        .children(selected.then(|| {
            div()
                .flex_none()
                .pr_3()
                .debug_selector(move || selected_selector.clone())
                .child(icon(IconName::Check, theme::palette().accent))
        }))
}

pub fn overflow_menu(
    menu: OverflowMenu,
    on_toggle: ClickHandler,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Option<Div> {
    let OverflowMenu { trigger_id, tooltip, items, open } = menu;
    if items.is_empty() {
        return None;
    }
    let panel = open
        .then(|| div().flex().flex_col().children(items.into_iter().map(row)).into_any_element());
    Some(dropdown_host(
        icon_button(
            trigger_id,
            IconName::Ellipsis,
            tooltip,
            IconButtonKind::Chrome { enabled: true },
            on_toggle,
        ),
        panel,
        theme::TAB_MENU_WIDTH_PX,
        DropdownAlign::Start,
        on_dismiss,
    ))
}
