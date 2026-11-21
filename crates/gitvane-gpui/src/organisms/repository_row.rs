use gpui::prelude::*;
use std::rc::Rc;

use gpui::{ClickEvent, Div, MouseButton, SharedString, Stateful, deferred, div, px, rgb};
use workspace_runtime::dashboard_actions::RecentAction;

use crate::atoms::{
    BadgeTone, ButtonKind, ClickHandler, IconName, MouseDownHandler, TooltipExt, badge, button,
    icon, muted_text, status_dot,
};
use crate::copy;
use crate::element_ids::{
    repository_action_id, repository_action_selector, repository_card_id, repository_card_selector,
    repository_current_selector, repository_menu_id, repository_menu_selector,
    unavailable_state_selector,
};
use crate::model::{RowBody, RowView, StatusTone};
use crate::molecules::{fixed_column, main_columns, name_column, row_cells};
use crate::theme;

pub struct RepositoryRowHandlers {
    pub primary: ClickHandler,
    pub remove: MouseDownHandler,
    pub toggle_menu: ClickHandler,
    pub dismiss_menu: MouseDownHandler,
}

fn status_color(tone: StatusTone) -> u32 {
    match tone {
        StatusTone::Clean => theme::palette().success,
        StatusTone::Dirty | StatusTone::Stale => theme::palette().warning,
        StatusTone::Conflict | StatusTone::Unavailable => theme::palette().danger,
        StatusTone::Loading => theme::palette().text_muted,
    }
}

fn unavailable_cell(message: &'static str, path: &str) -> Div {
    let selector = unavailable_state_selector(path);
    fixed_column(theme::DATA_SPAN_WIDTH_PX)
        .truncate()
        .text_sm()
        .debug_selector(move || selector)
        .text_color(rgb(theme::palette().text_secondary))
        .child(message)
}

fn data_cells(body: &RowBody, path: &str) -> Div {
    match body {
        RowBody::Loading => row_cells(path, [copy::UNKNOWN; 3]),
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            row_cells(path, [summary.head.clone(), summary.changes(), summary.sync.clone()])
        }
        RowBody::Unavailable(message) => unavailable_cell(message, path),
        RowBody::Remote { live: false } => unavailable_cell(copy::REMOTE_CLOSED, path),
        RowBody::Remote { live: true } => row_cells(path, [copy::REMOTE_LIVE; 3]),
    }
}

fn checked_line(row: &RowView) -> String {
    match &row.body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => copy::checked_at(&summary.checked_at),
        _ if row.open_tab => copy::OPEN_TAB.to_owned(),
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { .. } => {
            copy::UNKNOWN.to_owned()
        }
    }
}

fn primary_label(action: RecentAction) -> &'static str {
    match action {
        RecentAction::Open => copy::OPEN,
        RecentAction::Resume => copy::RESUME,
        RecentAction::Regrant | RecentAction::ReopenRemote => copy::REOPEN,
        RecentAction::Remove => copy::REMOVE_RECENT,
    }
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
        .border_color(rgb(theme::palette().panel_border))
        .bg(rgb(theme::palette().surface_raised))
        .child(
            div()
                .id(repository_action_id(path, RecentAction::Remove))
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme::palette().panel_background)))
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
    toggle_menu: ClickHandler,
    dismiss_menu: MouseDownHandler,
) -> Div {
    let trigger_selector = repository_menu_selector(&row.path);
    let trigger = div()
        .id(repository_menu_id(&row.path))
        .debug_selector(move || trigger_selector)
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            toggle_menu(event, window, cx)
        })
        .child(icon(IconName::Ellipsis, theme::palette().text_secondary));
    div()
        .relative()
        .flex_none()
        .when(menu_open, |wrapper| wrapper.on_mouse_down_out(dismiss_menu))
        .child(trigger)
        .children(menu_open.then(|| deferred(menu_item(&row.path, remove)).with_priority(1)))
}

fn operation_label(body: &RowBody) -> Option<&'static str> {
    match body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => summary.operation,
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { .. } => None,
    }
}

fn title_line(row: &RowView) -> Div {
    let selector = repository_current_selector(&row.path);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_none().text_sm().child(SharedString::from(row.title.clone())))
        .children(
            row.host
                .clone()
                .map(|host| div().min_w_0().truncate().child(badge(host, BadgeTone::Neutral))),
        )
        .children((row.status == StatusTone::Unavailable).then(|| {
            div().min_w_0().truncate().child(badge(copy::SUMMARY_ATTENTION, BadgeTone::Neutral))
        }))
        .children(
            operation_label(&row.body)
                .map(|label| div().min_w_0().truncate().child(badge(label, BadgeTone::Warning))),
        )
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
) -> Stateful<Div> {
    let selector = repository_card_selector(&row.path);
    let RepositoryRowHandlers { primary, remove, toggle_menu, dismiss_menu } = handlers;
    let primary: Rc<ClickHandler> = Rc::new(primary);
    let open_row = Rc::clone(&primary);
    let primary = button(
        ButtonKind::Secondary,
        repository_action_id(&row.path, row.actions.primary),
        primary_label(row.actions.primary),
        !(reopening && row.actions.primary == RecentAction::ReopenRemote),
        move |event, window, cx| {
            cx.stop_propagation();
            primary(event, window, cx)
        },
    );
    let action_cell = fixed_column(theme::ACTION_WIDTH_PX)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap_2()
        .child(muted_text(SharedString::from(checked_line(row))))
        .child(
            div().flex().flex_none().items_center().gap_2().child(primary).child(overflow_menu(
                row,
                menu_open,
                remove,
                toggle_menu,
                dismiss_menu,
            )),
        );
    div()
        .id(repository_card_id(&row.path))
        .debug_selector(move || selector)
        .cursor_pointer()
        .on_click(move |event: &ClickEvent, window, cx| open_row(event, window, cx))
        .when_some(row.last_opened.as_deref(), |card, date| card.hint(copy::last_opened(date)))
        .flex()
        .items_center()
        .gap(px(theme::CELL_GAP_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .py(px(theme::palette().row_padding_y_px))
        .border_t_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(icon(IconName::Folder, theme::palette().text_secondary))
        .child(status_dot(status_color(row.status)))
        .child(
            main_columns()
                .child(
                    name_column().flex().flex_col().child(title_line(row)).child(
                        div()
                            .truncate()
                            .child(muted_text(SharedString::from(row.display_path.clone()))),
                    ),
                )
                .child(data_cells(&row.body, &row.path)),
        )
        .child(action_cell)
}
