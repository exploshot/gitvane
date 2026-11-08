use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, MouseButton, MouseDownEvent, SharedString, Window, deferred, div, px, rgb,
};
use workspace_runtime::dashboard_actions::RecentAction;

use crate::atoms::{BadgeTone, IconName, action_button, badge, icon, muted_text, status_dot};
use crate::copy;
use crate::element_ids::{
    repository_action_id, repository_action_selector, repository_card_selector,
    repository_current_selector, repository_menu_id, repository_menu_selector,
    unavailable_state_selector,
};
use crate::model::{RowBody, RowView, StatusTone};
use crate::molecules::row_cells;
use crate::theme;

pub type CardActionHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub type MouseDownHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

pub struct RepositoryRowHandlers {
    pub primary: CardActionHandler,
    pub remove: MouseDownHandler,
    pub toggle_menu: CardActionHandler,
    pub dismiss_menu: MouseDownHandler,
}

fn status_color(tone: StatusTone) -> u32 {
    match tone {
        StatusTone::Clean => theme::SUCCESS,
        StatusTone::Dirty | StatusTone::Stale => theme::WARNING,
        StatusTone::Conflict | StatusTone::Unavailable => theme::DANGER,
        StatusTone::Loading => theme::TEXT_MUTED,
    }
}

fn unavailable_cells(message: &'static str, path: &str) -> Div {
    let selector = unavailable_state_selector(path);
    div()
        .debug_selector(move || selector)
        .w(px(theme::COLUMN_WIDTH_PX * 3.0 + theme::CELL_GAP_PX * 2.0))
        .flex_none()
        .truncate()
        .text_sm()
        .text_color(rgb(theme::DANGER))
        .child(message)
}

fn cells_of(body: &RowBody, path: &str) -> Div {
    match body {
        RowBody::Loading => row_cells(copy::UNKNOWN, copy::UNKNOWN, copy::UNKNOWN),
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            row_cells(&summary.head, &summary.changes(), &summary.sync)
        }
        RowBody::Unavailable(message) => unavailable_cells(message, path),
        RowBody::RemoteClosed => unavailable_cells(copy::REMOTE_CLOSED, path),
    }
}

fn checked_line(body: &RowBody) -> String {
    match body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => copy::checked_at(&summary.checked_at),
        RowBody::Loading => copy::CHECKING.to_owned(),
        RowBody::Unavailable(_) | RowBody::RemoteClosed => copy::UNKNOWN.to_owned(),
    }
}

fn primary_label(action: RecentAction, reopening: bool) -> &'static str {
    match action {
        RecentAction::Open => copy::OPEN,
        RecentAction::Resume => copy::RESUME,
        RecentAction::Regrant => copy::REOPEN,
        RecentAction::ReopenRemote if reopening => copy::REOPENING,
        RecentAction::ReopenRemote => copy::REOPEN,
        RecentAction::Remove => copy::REMOVE_RECENT,
    }
}

fn primary_button(
    path: &str,
    action: RecentAction,
    reopening: bool,
    handler: CardActionHandler,
) -> Div {
    let selector = repository_action_selector(path, action);
    let enabled = !(reopening && action == RecentAction::ReopenRemote);
    div().debug_selector(move || selector).child(action_button(
        repository_action_id(path, action),
        primary_label(action, reopening),
        enabled,
        move |event, window, cx| handler(event, window, cx),
    ))
}

fn menu_item(path: &str, handler: MouseDownHandler) -> Div {
    let selector = repository_action_selector(path, RecentAction::Remove);
    div()
        .debug_selector(move || selector)
        .w(px(theme::MENU_WIDTH_PX))
        .occlude()
        .absolute()
        .top_full()
        .right_0()
        .mt_1()
        .p_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .bg(rgb(theme::SURFACE_RAISED))
        .child(
            div()
                .id(repository_action_id(path, RecentAction::Remove))
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme::PANEL_BACKGROUND)))
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    handler(event, window, cx)
                })
                .child(copy::REMOVE_RECENT),
        )
}

fn overflow_menu(
    row: &RowView,
    menu_open: bool,
    remove: MouseDownHandler,
    toggle_menu: CardActionHandler,
    dismiss_menu: MouseDownHandler,
) -> Div {
    let trigger_selector = repository_menu_selector(&row.path);
    let trigger = div().debug_selector(move || trigger_selector).child(
        div()
            .id(repository_menu_id(&row.path))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .on_click(move |event, window, cx| toggle_menu(event, window, cx))
            .child(icon(IconName::Ellipsis, theme::TEXT_SECONDARY)),
    );
    div()
        .relative()
        .flex_none()
        .when(menu_open, |wrapper| wrapper.on_mouse_down_out(dismiss_menu))
        .child(trigger)
        .children(menu_open.then(|| deferred(menu_item(&row.path, remove)).with_priority(1)))
}

fn title_line(row: &RowView) -> Div {
    let selector = repository_current_selector(&row.path);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().min_w_0().truncate().text_sm().child(SharedString::from(row.title.clone())))
        .children(row.actions.current.then(|| {
            div()
                .debug_selector(move || selector)
                .flex_none()
                .child(badge(copy::CURRENT, BadgeTone::Accent))
        }))
}

pub fn repository_row(
    row: &RowView,
    reopening: bool,
    menu_open: bool,
    handlers: RepositoryRowHandlers,
) -> Div {
    let selector = repository_card_selector(&row.path);
    let RepositoryRowHandlers { primary, remove, toggle_menu, dismiss_menu } = handlers;
    let primary = primary_button(&row.path, row.actions.primary, reopening, primary);
    let action_cell = div()
        .w(px(theme::ACTION_WIDTH_PX))
        .flex_none()
        .flex()
        .items_center()
        .justify_end()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(muted_text(SharedString::from(checked_line(&row.body)))),
        )
        .child(primary)
        .child(overflow_menu(row, menu_open, remove, toggle_menu, dismiss_menu));
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_3()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py(px(theme::ROW_PADDING_Y_PX))
        .border_t_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .child(icon(IconName::Folder, theme::TEXT_SECONDARY))
        .child(status_dot(status_color(row.status)))
        .child(div().flex().flex_col().flex_1().min_w_0().child(title_line(row)).child(
            div().truncate().child(muted_text(SharedString::from(row.display_path.clone()))),
        ))
        .child(cells_of(&row.body, &row.path))
        .child(action_cell)
}
