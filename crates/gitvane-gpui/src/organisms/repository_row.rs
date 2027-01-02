use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use texts::Caption;

use gpui::{ClickEvent, Div, Role, SharedString, Stateful, div, px, rgb};
use workspace_runtime::dashboard_actions::RecentAction;

use crate::atoms::{
    BadgeTone, ChipSize, ClickHandler, FocusWire, IconButtonKind, IconName, TooltipExt, badge,
    icon_badge, icon_button, meta_text, muted_text, named, outline_chip, press, text_action,
};
use crate::copy;
use crate::element_ids::{
    repository_action_selector, repository_card_id, repository_card_selector,
    repository_current_selector, repository_pin_id, unavailable_state_selector,
};
use crate::model::{ReadySummary, RowBody, RowView, middle_ellipsis};
use crate::theme::{self, ThemeStyle};

const REPOSITORY_ROW_GROUP: &str = "repository-row";

fn ready_state(summary: &ReadySummary) -> Div {
    match (&summary.conflicts, summary.changed) {
        (Some(conflicts), _) => {
            icon_badge(IconName::TriangleAlert, conflicts.clone(), BadgeTone::Danger)
        }
        (None, 0) => icon_badge(IconName::CircleCheck, copy::COMMON_CLEAN, BadgeTone::Success),
        (None, changed) => {
            icon_badge(IconName::CircleDot, copy::state_changed(changed), BadgeTone::Warning)
        }
    }
}

fn unavailable_state(
    label: impl Into<SharedString>,
    tone: BadgeTone,
    icon: IconName,
    path: &str,
) -> Div {
    let selector = unavailable_state_selector(path);
    div().min_w_0().debug_selector(move || selector).child(icon_badge(icon, label, tone))
}

fn state_badge(row: &RowView) -> Div {
    match &row.body {
        RowBody::Loading => icon_badge(IconName::Loader, copy::COMMON_CHECKING, BadgeTone::Neutral),
        RowBody::Ready(summary) => ready_state(summary),
        RowBody::Stale(_) => icon_badge(IconName::Clock, copy::COMMON_STALE, BadgeTone::Warning),
        RowBody::Unavailable(message) => {
            unavailable_state(message.clone(), BadgeTone::Danger, IconName::CircleX, &row.path)
        }
        RowBody::Remote { live: false } => unavailable_state(
            copy::STATE_SESSION_CLOSED,
            BadgeTone::Danger,
            IconName::Server,
            &row.path,
        ),
        RowBody::Remote { live: true } => {
            icon_badge(IconName::Server, copy::STATE_SESSION_LIVE, BadgeTone::Success)
        }
    }
}

fn checked_line(row: &RowView) -> Option<String> {
    match &row.body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            Some(copy::checked_at(&summary.checked_at))
        }
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { .. } => {
            row.open_tab.then(|| copy::OPEN_TAB.as_str().to_owned())
        }
    }
}

fn branch_chip(row: &RowView) -> Option<Div> {
    match &row.body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            Some(outline_chip(summary.head.clone(), BadgeTone::Neutral, ChipSize::Regular))
        }
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { .. } => None,
    }
}

fn sync_chip(row: &RowView) -> Option<Div> {
    match &row.body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            match (summary.behind, &summary.unsynced) {
                (Some(count), _) => {
                    Some(outline_chip(copy::pull_chip(count), BadgeTone::Info, ChipSize::Regular))
                }
                (None, Some(label)) => {
                    Some(outline_chip(label.clone(), BadgeTone::Neutral, ChipSize::Regular))
                }
                (None, None) => None,
            }
        }
        RowBody::Remote { live: false } => {
            Some(outline_chip(copy::COMMON_RECONNECT, BadgeTone::Danger, ChipSize::Regular))
        }
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { live: true } => None,
    }
}

fn operation_badge(row: &RowView) -> Option<Div> {
    match &row.body {
        RowBody::Ready(summary) | RowBody::Stale(summary) => {
            summary.operation.map(|label| badge(label, BadgeTone::Warning))
        }
        RowBody::Loading | RowBody::Unavailable(_) | RowBody::Remote { .. } => None,
    }
}

fn row_action(
    path: &str,
    kind: RecentAction,
    label: impl Into<Caption>,
    handler: ClickHandler,
    revealed: bool,
    (ring, cx): FocusWire<'_>,
) -> Stateful<Div> {
    let label: Caption = label.into();
    let id = SharedString::from(repository_action_selector(path, kind));
    let action = text_action(
        id.clone(),
        label,
        press(move |event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            handler(event, window, cx)
        }),
    );
    let action = if revealed {
        action
    } else {
        action
            .opacity(theme::REVEAL_HIDDEN_OPACITY)
            .group_hover(REPOSITORY_ROW_GROUP, |style| style.opacity(theme::REVEAL_VISIBLE_OPACITY))
            .focus(|style| style.opacity(theme::REVEAL_VISIBLE_OPACITY))
    };
    ring.wrap(action, &id, cx)
}

fn title_line(row: &RowView, blocked: bool) -> Div {
    let primary = (row.actions.primary != RecentAction::Relocate)
        .then(|| repository_action_selector(&row.path, row.actions.primary));
    let current = repository_current_selector(&row.path);
    layout::inline(layout::NORMAL)
        .when_some(primary, |line, selector| line.debug_selector(move || selector))
        .when(blocked, |line| line.opacity(theme::DISABLED_OPACITY))
        .child(
            div().min_w_0().truncate().type_primary().child(SharedString::from(row.title.clone())),
        )
        .children(branch_chip(row))
        .children(row.host.clone().map(|host| badge(host, BadgeTone::Neutral)))
        .children(operation_badge(row))
        .children(row.actions.current.then(|| {
            div()
                .debug_selector(move || current)
                .flex_none()
                .child(badge(copy::COMMON_CURRENT.as_str(), BadgeTone::Accent))
        }))
}

fn pin_toggle(
    path: &str,
    pinned: bool,
    toggle: ClickHandler,
    (ring, cx): FocusWire<'_>,
) -> Stateful<Div> {
    let label = if pinned { copy::UNPIN_REPOSITORY } else { copy::PIN_REPOSITORY };
    let id = repository_pin_id(path);
    let button = icon_button(
        id.clone(),
        IconName::Pin,
        label.as_str(),
        IconButtonKind::Toggle { pressed: pinned },
        press(move |event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            toggle(event, window, cx)
        }),
    );
    ring.wrap(button, &id, cx)
}

pub struct RepositoryRowHandlers {
    pub primary: ClickHandler,
    pub toggle_pin: ClickHandler,
    pub relocate: ClickHandler,
    pub remove: ClickHandler,
}

pub fn repository_row(
    row: &RowView,
    reopening: bool,
    pinned: bool,
    handlers: RepositoryRowHandlers,
    focus: FocusWire<'_>,
) -> Stateful<Div> {
    let RepositoryRowHandlers { primary, toggle_pin, relocate, remove } = handlers;
    let missing = row.actions.primary == RecentAction::Relocate;
    let selector = repository_card_selector(&row.path);
    let wash = rgb(theme::palette().surface);
    let blocked = reopening && row.actions.primary == RecentAction::ReopenRemote;
    let card = div().id(repository_card_id(&row.path));
    named(card, Role::Button, row.title.clone())
        .debug_selector(move || selector)
        .group(REPOSITORY_ROW_GROUP)
        .when(!blocked, |card| {
            card.cursor_pointer().on_click(primary).hover(|hover| hover.bg(wash))
        })
        .when_some(row.last_opened.as_deref().filter(|_| !blocked), |card, date| {
            card.hint(copy::last_opened(date))
        })
        .when(blocked, |card| card.hint(copy::REOPEN_ALREADY))
        .flex()
        .flex_col()
        .gap_1()
        .px(px(theme::SPACE_16_PX))
        .py(px(theme::palette().row_padding_y_px))
        .border_t_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(title_line(row, blocked))
        .child(muted_text(SharedString::from(middle_ellipsis(
            &row.display_path,
            theme::REPOSITORY_PATH_MAX_CHARS,
        ))))
        .child(
            layout::inline(layout::NORMAL)
                .flex_wrap()
                .child(state_badge(row))
                .children(sync_chip(row))
                .children(checked_line(row).map(|line| meta_text(SharedString::from(line))))
                .child(pin_toggle(&row.path, pinned, toggle_pin, focus).ml_auto())
                .children(missing.then(|| {
                    row_action(
                        &row.path,
                        RecentAction::Relocate,
                        copy::RELOCATE_REPOSITORY,
                        relocate,
                        true,
                        focus,
                    )
                }))
                .children(row.recorded.then(|| {
                    row_action(
                        &row.path,
                        RecentAction::Remove,
                        copy::COMMON_REMOVE,
                        remove,
                        missing,
                        focus,
                    )
                })),
        )
}
