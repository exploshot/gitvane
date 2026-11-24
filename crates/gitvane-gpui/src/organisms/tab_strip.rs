use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Decorations, Div, MouseButton, MouseDownEvent, Pixels, Role,
    ScrollHandle, SharedString, Stateful, Window, div, px, rgb,
};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, IconSize, TooltipExt, action_click, icon, icon_button,
    icon_sized, named, pressable,
};
use crate::copy;
use crate::element_ids::{
    NAV_BACK_ID, NAV_FORWARD_ID, SEARCH_TRIGGER_ID, SOURCE_CLONE_ID, SOURCE_MENU_ID,
    SOURCE_OPEN_ID, SOURCE_REMOTE_ID, TAB_DASHBOARD_ID, TAB_MENU_ID, TAB_NEW_ID,
    TAB_STRIP_SCROLL_ID, TAB_STRIP_SELECTOR, tab_menu_repository_id, tab_menu_selected_selector,
    tab_repository_id,
};
use crate::model::{ChromeAction, ShellEntry, TabStatus, WindowControlAction};
use crate::molecules::{
    DropdownAlign, OverflowItem, OverflowMenu, TabRepository, WindowControlHandler, WorkspaceTab,
    dropdown_host, icon_menu_row, overflow_menu, perform_window_control, split_button,
    window_controls, workspace_tab,
};
use crate::shortcuts::OpenCommandPalette;
use crate::theme;

pub struct RepositoryTab {
    pub label: SharedString,
    pub status: TabStatus,
    pub offset_px: f32,
}

pub type TabPressHandler = Rc<dyn Fn(usize, &MouseDownEvent, &mut Window, &mut App)>;

#[derive(Default)]
pub struct TabScroll {
    handle: ScrollHandle,
    revealed: Cell<Option<(usize, usize)>>,
}

impl TabScroll {
    pub fn tab_rects(&self) -> Vec<Bounds<Pixels>> {
        (0..).map_while(|at| self.handle.bounds_for_item(at)).collect()
    }

    pub fn offset_x(&self) -> f32 {
        f32::from(self.handle.offset().x)
    }

    pub fn reveal_active_again(&self) {
        self.revealed.set(None);
    }

    pub fn scroll_toward_edge(&self, pointer_x: f32) {
        let strip = self.handle.bounds();
        let left = f32::from(strip.left());
        let right = f32::from(strip.right());
        let step = if pointer_x < left + theme::TAB_EDGE_SCROLL_PX {
            theme::TAB_EDGE_SCROLL_PX
        } else if pointer_x > right - theme::TAB_EDGE_SCROLL_PX {
            -theme::TAB_EDGE_SCROLL_PX
        } else {
            return;
        };
        let mut offset = self.handle.offset();
        offset.x = (offset.x + px(step)).max(-self.handle.max_offset().x).min(px(0.0));
        self.handle.set_offset(offset);
    }
}

pub struct TabStrip<'a> {
    pub scroll: Rc<TabScroll>,
    pub entries: &'a [ShellEntry],
    pub repositories: Vec<RepositoryTab>,
    pub maximized: bool,
    pub decorations: Decorations,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub tab_menu_open: bool,
    pub source_menu_open: bool,
    pub opening: bool,
    pub search_hint: Option<SharedString>,
}

struct Tab {
    entry: ShellEntry,
    id: SharedString,
    icon: IconName,
    label: SharedString,
    repository: Option<TabRepository>,
    offset_px: f32,
    action: ChromeAction,
    close: ChromeAction,
}

fn tabs(props: &TabStrip) -> Vec<Tab> {
    props
        .entries
        .iter()
        .filter_map(|entry| match entry.tab {
            None => Some(Tab {
                entry: *entry,
                id: SharedString::from(TAB_DASHBOARD_ID),
                icon: IconName::House,
                label: SharedString::from(copy::TAB_DASHBOARD),
                repository: None,
                offset_px: 0.0,
                action: ChromeAction::Select(entry.page),
                close: ChromeAction::Select(entry.page),
            }),
            Some(index) => props.repositories.get(index).map(|repository| Tab {
                entry: *entry,
                id: tab_repository_id(index),
                icon: IconName::Folder,
                label: repository.label.clone(),
                repository: Some(TabRepository { index, status: repository.status.clone() }),
                offset_px: repository.offset_px,
                action: ChromeAction::SelectTab(index),
                close: ChromeAction::CloseTab(index),
            }),
        })
        .collect()
}

fn window_drag_exempt<E: InteractiveElement + IntoElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn navigation(props: &TabStrip, on_action: &ActionHandler<ChromeAction>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::NAV_GAP_PX))
        .child(icon_button(
            NAV_BACK_ID,
            IconName::ChevronLeft,
            copy::NAV_BACK,
            IconButtonKind::Chrome { enabled: props.can_go_back },
            action_click(on_action, ChromeAction::Back),
        ))
        .child(icon_button(
            NAV_FORWARD_ID,
            IconName::ChevronRight,
            copy::NAV_FORWARD,
            IconButtonKind::Chrome { enabled: props.can_go_forward },
            action_click(on_action, ChromeAction::Forward),
        ))
}

fn overflow(tabs: &[Tab], open: bool, on_action: &ActionHandler<ChromeAction>) -> Option<Div> {
    let items = tabs
        .iter()
        .filter_map(|tab| tab.repository.as_ref().map(|repository| (tab, repository.index)))
        .map(|(tab, index)| OverflowItem {
            id: tab_menu_repository_id(index),
            label: tab.label.clone(),
            selected: tab.entry.selected.then(|| tab_menu_selected_selector(index)),
            on_click: Box::new(action_click(on_action, tab.action)),
        })
        .collect();
    let dismiss = Rc::clone(on_action);
    overflow_menu(
        OverflowMenu { trigger_id: TAB_MENU_ID, tooltip: copy::TAB_MENU, items, open, focus: None },
        Box::new(action_click(on_action, ChromeAction::ToggleTabMenu)),
        move |_, _, cx| dismiss(ChromeAction::DismissTabMenu, cx),
    )
}

fn source_menu(open: bool, on_action: &ActionHandler<ChromeAction>) -> Option<AnyElement> {
    let rows = [
        (SOURCE_REMOTE_ID, IconName::Server, copy::SOURCE_REMOTE, ChromeAction::OpenRemoteConnect),
        (SOURCE_CLONE_ID, IconName::FolderDown, copy::SOURCE_CLONE, ChromeAction::OpenClone),
    ];
    open.then(|| {
        div()
            .flex()
            .flex_col()
            .p(px(theme::MENU_PADDING_PX))
            .children(rows.into_iter().map(|(id, glyph, label, action)| {
                div().debug_selector(move || id.to_owned()).child(icon_menu_row(
                    id,
                    icon_sized(glyph, IconSize::Control, theme::palette().text),
                    label,
                    true,
                    false,
                    action_click(on_action, action),
                ))
            }))
            .into_any_element()
    })
}

fn open_button(open: bool, opening: bool, on_action: &ActionHandler<ChromeAction>) -> Div {
    let palette = theme::palette();
    let primary = pressable(
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(theme::CHROME_BUTTON_PX))
            .bg(rgb(palette.surface_raised))
            .text_sm()
            .child(icon(IconName::Folder, palette.text_secondary))
            .child(copy::SOURCE_OPEN),
        SOURCE_OPEN_ID,
        !opening,
        action_click(on_action, ChromeAction::OpenRepository),
    )
    .debug_selector(|| SOURCE_OPEN_ID.to_owned());
    let chevron = pressable(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(theme::SPLIT_CHEVRON_WIDTH_PX))
            .h(px(theme::CHROME_BUTTON_PX))
            .bg(rgb(palette.surface_raised))
            .child(icon(IconName::ChevronDown, palette.text_secondary)),
        SOURCE_MENU_ID,
        true,
        action_click(on_action, ChromeAction::ToggleSourceMenu),
    )
    .debug_selector(|| SOURCE_MENU_ID.to_owned())
    .hint(copy::SOURCE_MENU);
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        split_button(primary, chevron),
        source_menu(open, on_action),
        theme::SOURCE_MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(ChromeAction::DismissSourceMenu, cx),
    )
}

fn search_trigger(hint: Option<SharedString>) -> Stateful<Div> {
    let palette = theme::palette();
    let shortcut = hint.clone();
    named(
        pressable(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .flex_shrink_1()
                .min_w_0()
                .w(px(theme::SEARCH_TRIGGER_WIDTH_PX))
                .h(px(theme::CHROME_BUTTON_PX))
                .rounded(px(theme::CHROME_RADIUS_PX))
                .bg(rgb(palette.surface_raised))
                .text_sm()
                .text_color(rgb(palette.text_secondary))
                .child(icon(IconName::Search, palette.text_secondary))
                .child(div().flex_1().min_w_0().truncate().child(copy::SEARCH_TRIGGER))
                .children(hint.map(|hint| {
                    div().flex_none().font_family(theme::MONO_FONT_FAMILY).child(hint)
                })),
            SEARCH_TRIGGER_ID,
            true,
            |_, window, cx| window.dispatch_action(Box::new(OpenCommandPalette), cx),
        ),
        Role::Button,
        copy::SEARCH_TRIGGER,
    )
    .when_some(shortcut, |trigger, shortcut| trigger.aria_keyshortcuts(shortcut))
    .debug_selector(|| SEARCH_TRIGGER_ID.to_owned())
    .hint(copy::SEARCH_TRIGGER)
}

pub fn tab_strip(
    props: TabStrip,
    on_action: &ActionHandler<ChromeAction>,
    on_window: &WindowControlHandler,
    on_press: &TabPressHandler,
) -> Div {
    let tabs = tabs(&props);
    let reveal = tabs.iter().position(|tab| tab.entry.selected).map(|at| (at, tabs.len()));
    let widths = props.scroll.tab_rects();
    if let Some((at, _)) = reveal.filter(|key| props.scroll.revealed.get() != Some(*key)) {
        props.scroll.handle.scroll_to_item(at);
    }
    props.scroll.revealed.set(reveal);
    let strip = tabs.iter().enumerate().fold(
        div()
            .debug_selector(|| TAB_STRIP_SELECTOR.to_owned())
            .flex()
            .flex_1()
            .min_w_0()
            .gap(px(theme::TAB_GAP_PX))
            .id(TAB_STRIP_SCROLL_ID)
            .overflow_x_scroll()
            .track_scroll(&props.scroll.handle),
        |strip, (at, tab)| {
            let press = Rc::clone(on_press);
            let slot = tab.repository.as_ref().map(|repository| repository.index);
            strip.child(workspace_tab(
                WorkspaceTab {
                    id: tab.id.clone(),
                    icon: tab.icon,
                    label: tab.label.clone(),
                    current: tab.entry.selected,
                    repository: tab.repository.clone(),
                    offset_px: tab.offset_px,
                    compact: widths.get(at).is_some_and(|rect| {
                        f32::from(rect.size.width) < theme::TAB_PILLS_MIN_WIDTH_PX
                    }),
                },
                action_click(on_action, tab.action),
                action_click(on_action, tab.close),
                move |event, window, cx| {
                    if let Some(index) = slot {
                        press(index, event, window, cx)
                    }
                },
            ))
        },
    );
    div()
        .flex()
        .items_center()
        .gap(px(theme::TOPBAR_GAP_PX))
        .flex_none()
        .w_full()
        .min_w_0()
        .h(px(theme::TITLEBAR_HEIGHT_PX))
        .pl(px(theme::TITLEBAR_INSET_PX))
        .pr(px(theme::TOPBAR_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                perform_window_control(WindowControlAction::ToggleMaximize, window)
            } else {
                window.start_window_move()
            }
        })
        .child(window_drag_exempt(navigation(&props, on_action)))
        .children(overflow(&tabs, props.tab_menu_open, on_action).map(window_drag_exempt))
        .child(strip)
        .child(window_drag_exempt(icon_button(
            TAB_NEW_ID,
            IconName::Plus,
            copy::TAB_NEW,
            IconButtonKind::Chrome { enabled: !props.opening },
            action_click(on_action, ChromeAction::OpenRepository),
        )))
        .child(window_drag_exempt(search_trigger(props.search_hint.clone())))
        .child(window_drag_exempt(open_button(props.source_menu_open, props.opening, on_action)))
        .children(
            window_controls(props.decorations, props.maximized, on_window).map(window_drag_exempt),
        )
}
