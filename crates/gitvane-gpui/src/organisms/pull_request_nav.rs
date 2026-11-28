use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestCounts, DashboardPullRequestFilter,
};
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Svg, Window, div, px, rgb};

use crate::atoms::{
    ClickHandler, IconButtonKind, IconName, IconSize, SurfaceVariant, action_click, control_chrome,
    count_badge, icon_button, icon_sized, pressable, selected_row, surface,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_NEW_ID, MULTIPLAN_SWITCH_PREFIX, MULTIPLAN_TAB_ID, PR_NAV_SELECTOR,
    PR_SAVED_SCROLL_ID, SAVED_NEW_VIEW_ID, SAVED_SAVE_CURRENT_ID, prefixed_id,
    pull_request_filter_id, saved_row_action_id, saved_row_selector,
};
use crate::model::{
    MultiplanChoice, SavedAction, SavedField, SavedKind, SavedPullRequests, SavedRow, ViewMove,
    filter_label,
};
use crate::molecules::{STASH_ROW_GROUP, group_heading, stash_row_actions};
use crate::organisms::SavedHandler;
use crate::theme;

pub struct PullRequestNavView<'a> {
    pub width_px: f32,
    pub counts: Option<DashboardPullRequestCounts>,
    pub filter: DashboardPullRequestFilter,
    pub multiplan_selected: bool,
    pub programmes: Vec<MultiplanChoice>,
    pub saved: &'a SavedPullRequests,
}

pub struct PullRequestNavHandlers<'a> {
    pub on_filter: &'a dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    pub on_multiplan: ClickHandler,
    pub on_compose: ClickHandler,
    pub on_programme: &'a dyn Fn(&str) -> ClickHandler,
    pub on_action: &'a SavedHandler,
}

struct Node {
    id: SharedString,
    label: SharedString,
    count: Option<String>,
    selected: bool,
    cursor: bool,
    enabled: bool,
    leading: Option<Svg>,
}

fn node(
    spec: Node,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let Node { id, label, count, selected, cursor, enabled, leading } = spec;
    let palette = theme::palette();
    let selector = id.to_string();
    let frame = div()
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .h(px(theme::PR_NAV_NODE_HEIGHT_PX))
        .px(px(theme::PR_NAV_NODE_PADDING_X_PX))
        .rounded_md()
        .text_sm()
        .when(cursor, |frame| frame.bg(rgb(palette.wash_hover)));
    let frame = selected_row(frame, selected)
        .children(leading)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .children(count.map(count_badge));
    control_chrome(pressable(frame, id, enabled, on_click), enabled)
        .debug_selector(move || selector)
}

fn inbox(view: &PullRequestNavView<'_>, handlers: &PullRequestNavHandlers<'_>) -> Div {
    let active = (!view.multiplan_selected).then_some(view.filter);
    div().flex().flex_col().child(group_heading(copy::PR_NAV_INBOX, None)).children(
        DashboardPullRequestFilter::ORDERED.into_iter().map(|filter| {
            let handler = (handlers.on_filter)(filter);
            node(
                Node {
                    id: pull_request_filter_id(filter),
                    label: SharedString::from(filter_label(filter)),
                    count: view.counts.map(|counts| counts.of(filter).to_string()),
                    selected: active == Some(filter),
                    cursor: false,
                    enabled: true,
                    leading: None,
                },
                move |event, window, cx| handler(event, window, cx),
            )
        }),
    )
}

fn programmes(view: &PullRequestNavView<'_>, handlers: PullRequestNavHandlers<'_>) -> Div {
    let on_multiplan = handlers.on_multiplan;
    let compose = icon_button(
        MULTIPLAN_NEW_ID,
        IconName::Plus,
        copy::MULTIPLAN_NEW_PROGRAMME,
        IconButtonKind::Compact { enabled: true },
        handlers.on_compose,
    );
    let opener = view.programmes.is_empty().then(|| {
        node(
            Node {
                id: SharedString::from(MULTIPLAN_TAB_ID),
                label: SharedString::from(copy::MULTIPLAN_TAB),
                count: None,
                selected: view.multiplan_selected,
                cursor: false,
                enabled: true,
                leading: None,
            },
            move |event, window, cx| on_multiplan(event, window, cx),
        )
    });
    div()
        .flex()
        .flex_col()
        .child(group_heading(copy::PR_NAV_PROGRAMMES, Some(compose)))
        .children(opener)
        .children(view.programmes.iter().map(|choice| {
            let handler = (handlers.on_programme)(&choice.id);
            node(
                Node {
                    id: prefixed_id(MULTIPLAN_SWITCH_PREFIX, &choice.id),
                    label: SharedString::from(copy::programme_nav_label(
                        &choice.title,
                        choice.needs_you,
                    )),
                    count: choice.items.map(|items| items.to_string()),
                    selected: view.multiplan_selected && choice.active,
                    cursor: false,
                    enabled: true,
                    leading: None,
                },
                move |event, window, cx| handler(event, window, cx),
            )
        }))
}

fn saved_node(
    kind: SavedKind,
    row: &SavedRow,
    marks: (bool, bool),
    on_action: &SavedHandler,
) -> Div {
    let (selected, cursor) = marks;
    let slug = kind.slug();
    let mut actions = Vec::new();
    if row.can_move_up {
        actions.push((
            IconName::ChevronUp,
            copy::MODEL_ACTION_MOVE_UP,
            SavedAction::MoveView(row.id.clone(), ViewMove::Up),
        ));
    }
    if row.can_move_down {
        actions.push((
            IconName::ChevronDown,
            copy::MODEL_ACTION_MOVE_DOWN,
            SavedAction::MoveView(row.id.clone(), ViewMove::Down),
        ));
    }
    if row.editable {
        actions.push((IconName::Pencil, copy::SAVED_EDIT, SavedAction::Edit(row.id.clone())));
    }
    actions.push((IconName::X, copy::SAVED_DELETE, SavedAction::AskDelete(kind, row.id.clone())));
    let buttons = actions.into_iter().map(|(icon, label, action)| {
        icon_button(
            saved_row_action_id(slug, &row.id, label),
            icon,
            label,
            IconButtonKind::Compact { enabled: true },
            action_click(on_action, action),
        )
    });
    let leading = row
        .rejected
        .then(|| icon_sized(IconName::TriangleAlert, IconSize::Nav, theme::palette().warning));
    let body = node(
        Node {
            id: SharedString::from(saved_row_selector(slug, &row.id)),
            label: SharedString::from(row.name.clone()),
            count: row.count.clone(),
            selected,
            cursor,
            enabled: row.applicable,
            leading,
        },
        action_click(on_action, SavedAction::Apply(kind, row.id.clone())),
    );
    div().group(STASH_ROW_GROUP).relative().flex().child(body).child(stash_row_actions(buttons))
}

fn saved_section(
    kind: SavedKind,
    title: &'static str,
    saved: &SavedPullRequests,
    add: Option<Stateful<Div>>,
    on_action: &SavedHandler,
) -> Option<Div> {
    let rows = saved.rows(kind);
    if rows.is_empty() && add.is_none() {
        return None;
    }
    let applied = saved.applied().filter(|(applied_kind, _)| *applied_kind == kind);
    let list_focused = kind == SavedKind::View && saved.focused() == Some(SavedField::List);
    Some(div().flex().flex_col().child(group_heading(title, add)).children(
        rows.iter().enumerate().map(|(index, row)| {
            let selected = applied.is_some_and(|(_, id)| *id == row.id);
            let cursor = list_focused && index == saved.active_index();
            saved_node(kind, row, (selected, cursor), on_action)
        }),
    ))
}

pub fn pull_request_nav(view: PullRequestNavView<'_>, handlers: PullRequestNavHandlers<'_>) -> Div {
    let saved = view.saved;
    let on_action = handlers.on_action;
    let add_filter = icon_button(
        SAVED_SAVE_CURRENT_ID,
        IconName::Plus,
        copy::SAVED_SAVE_CURRENT,
        IconButtonKind::Compact { enabled: saved.naming().is_none() },
        action_click(on_action, SavedAction::BeginNaming),
    );
    let add_view = saved.account_id().map(|_| {
        icon_button(
            SAVED_NEW_VIEW_ID,
            IconName::Plus,
            copy::SAVED_NEW_VIEW,
            IconButtonKind::Compact { enabled: saved.editor().is_none() },
            action_click(on_action, SavedAction::NewView),
        )
    });
    let filters =
        saved_section(SavedKind::Filter, copy::PR_NAV_FILTERS, saved, Some(add_filter), on_action);
    let views = saved_section(SavedKind::View, copy::PR_NAV_VIEWS, saved, add_view, on_action);
    let inbox = inbox(&view, &handlers);
    let programme_list = programmes(&view, handlers);
    surface(SurfaceVariant::Island)
        .flex_none()
        .h_full()
        .w(px(view.width_px))
        .debug_selector(|| PR_NAV_SELECTOR.to_owned())
        .child(
            div()
                .id(PR_SAVED_SCROLL_ID)
                .flex()
                .flex_col()
                .gap_3()
                .p_2()
                .size_full()
                .overflow_y_scroll()
                .child(inbox)
                .child(programme_list)
                .children(filters)
                .children(views),
        )
}
