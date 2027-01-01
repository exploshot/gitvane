use crate::molecules::content_layout as layout;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{App, Div, MouseButton, Pixels, Point, SharedString, Stateful, Svg, div, px, rgb};

use crate::atoms::{
    ActionHandler, ClickHandler, IconButtonKind, IconName, IconSize, ScrollRegion, SurfaceVariant,
    action_press_if, control_chrome, count_badge, icon_button, icon_sized, press, pressable,
    selected_row, surface,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_NEW_ID, MULTIPLAN_SWITCH_PREFIX, MULTIPLAN_TAB_ID, PR_LOCAL_NAV_ID, PR_NAV_SELECTOR,
    PR_SAVED_SCROLL_ID, SAVED_NEW_VIEW_ID, SAVED_SAVE_CURRENT_ID, prefixed_id, saved_row_action_id,
    saved_row_selector,
};
use crate::model::{
    ContextTarget, MultiplanChoice, SavedAction, SavedField, SavedKind, SavedPullRequests, SavedRow,
};
use crate::molecules::{STASH_ROW_GROUP, group_heading, stash_row_actions};
use crate::organisms::SavedHandler;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub type SavedMenuHandler = ActionHandler<(ContextTarget, Point<Pixels>)>;

pub struct PullRequestNavView<'a> {
    pub width_px: f32,
    pub multiplan_selected: bool,
    pub local_selected: bool,
    pub local_count: usize,
    pub local_only: bool,
    pub programmes: Vec<MultiplanChoice>,
    pub saved: &'a SavedPullRequests,
}

pub struct PullRequestNavHandlers<'a> {
    pub on_multiplan: ClickHandler,
    pub on_local: ClickHandler,
    pub on_compose: ClickHandler,
    pub on_programme: &'a dyn Fn(&str) -> ClickHandler,
    pub on_action: &'a SavedHandler,
    pub on_menu: &'a SavedMenuHandler,
}

struct Node {
    id: SharedString,
    label: SharedString,
    count: Option<String>,
    selected: bool,
    cursor: bool,
    leading: Option<Svg>,
}

fn node(spec: Node, on_click: Option<ClickHandler>) -> Stateful<Div> {
    let Node { id, label, count, selected, cursor, leading } = spec;
    let palette = theme::palette();
    let selector = id.to_string();
    let frame = layout::inline(layout::NORMAL)
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(theme::sized(theme::ROW_H_PX)))
        .px(px(theme::SPACE_8_PX))
        .radius_md()
        .type_primary()
        .when(cursor, |frame| frame.bg(rgb(palette.wash_hover)));
    let frame = selected_row(frame, selected)
        .children(leading)
        .child(layout::flexible().truncate().child(label))
        .children(count.map(count_badge));
    let enabled = on_click.is_some();
    control_chrome(pressable(frame, id, on_click), enabled).debug_selector(move || selector)
}

fn programmes(
    view: &PullRequestNavView<'_>,
    on_multiplan: ClickHandler,
    on_compose: ClickHandler,
    on_programme: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let compose = icon_button(
        MULTIPLAN_NEW_ID,
        IconName::Layers,
        copy::MULTIPLAN_NEW_PROGRAMME,
        IconButtonKind::Compact,
        Some(on_compose),
    );
    let opener = view.programmes.is_empty().then(|| {
        node(
            Node {
                id: SharedString::from(MULTIPLAN_TAB_ID),
                label: SharedString::from(copy::MULTIPLAN_TAB),
                count: None,
                selected: view.multiplan_selected,
                cursor: false,
                leading: None,
            },
            Some(on_multiplan),
        )
    });
    v_flex().child(group_heading(copy::COMMON_PROGRAMMES, Some(compose))).children(opener).children(
        view.programmes.iter().map(|choice| {
            let handler = on_programme(&choice.id);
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
                    leading: None,
                },
                Some(handler),
            )
        }),
    )
}

fn local_bucket(view: &PullRequestNavView<'_>, on_local: ClickHandler) -> Div {
    v_flex().child(node(
        Node {
            id: SharedString::from(PR_LOCAL_NAV_ID),
            label: SharedString::from(copy::COMMON_LOCAL),
            count: Some(view.local_count.to_string()),
            selected: view.local_selected,
            cursor: false,
            leading: None,
        },
        Some(on_local),
    ))
}

fn saved_node(
    kind: SavedKind,
    row: &SavedRow,
    marks: (bool, bool),
    handlers: (&SavedHandler, &SavedMenuHandler),
) -> Div {
    let (selected, cursor) = marks;
    let (on_action, on_menu) = handlers;
    let target = ContextTarget::Saved(kind, row.clone());
    let open = {
        let on_menu = Rc::clone(on_menu);
        Rc::new(move |position: Point<Pixels>, cx: &mut App| {
            on_menu((target.clone(), position), cx)
        })
    };
    let more_open = Rc::clone(&open);
    let more = icon_button(
        saved_row_action_id(kind.slug(), &row.id, copy::COMMON_MORE_ACTIONS.as_str()),
        IconName::Ellipsis,
        copy::COMMON_MORE_ACTIONS.as_str(),
        IconButtonKind::Compact,
        press(move |event, _, cx| more_open(event.position(), cx)),
    );
    let leading = row
        .rejected
        .then(|| icon_sized(IconName::TriangleAlert, IconSize::Nav, theme::palette().warning));
    let body = node(
        Node {
            id: SharedString::from(saved_row_selector(kind.slug(), &row.id)),
            label: SharedString::from(row.name.clone()),
            count: row.count.clone(),
            selected,
            cursor,
            leading,
        },
        action_press_if(row.applicable, on_action, SavedAction::Apply(kind, row.id.clone())),
    )
    .on_mouse_down(MouseButton::Right, move |event, _, cx| open(event.position, cx));
    div()
        .group(STASH_ROW_GROUP)
        .relative()
        .flex()
        .child(body)
        .child(stash_row_actions(&row.id, [more]))
}

fn saved_section(
    kind: SavedKind,
    title: impl Into<Caption>,
    (saved, on_top): (&SavedPullRequests, bool),
    add: Option<Stateful<Div>>,
    handlers: (&SavedHandler, &SavedMenuHandler),
) -> Option<Div> {
    let title: Caption = title.into();
    let rows = saved.rows(kind);
    if rows.is_empty() && add.is_none() {
        return None;
    }
    let applied = saved.applied().filter(|(applied_kind, _)| on_top && *applied_kind == kind);
    let list_focused = kind == SavedKind::View && saved.focused() == Some(SavedField::List);
    Some(v_flex().child(group_heading(title, add)).children(rows.iter().enumerate().map(
        |(index, row)| {
            let selected = applied.is_some_and(|(_, id)| *id == row.id);
            let cursor = list_focused && index == saved.active_index();
            saved_node(kind, row, (selected, cursor), handlers)
        },
    )))
}

pub fn pull_request_nav(view: PullRequestNavView<'_>, handlers: PullRequestNavHandlers<'_>) -> Div {
    let saved = view.saved;
    let saved_on_top = !view.local_selected && !view.multiplan_selected;
    let on_action = handlers.on_action;
    let saved_handlers = (on_action, handlers.on_menu);
    let add_filter = icon_button(
        SAVED_SAVE_CURRENT_ID,
        IconName::Bookmark,
        copy::SAVED_SAVE_CURRENT,
        IconButtonKind::Compact,
        action_press_if(saved.naming().is_none(), on_action, SavedAction::BeginNaming),
    );
    let add_view = saved.account_id().map(|_| {
        icon_button(
            SAVED_NEW_VIEW_ID,
            IconName::ListFilter,
            copy::SAVED_NEW_VIEW,
            IconButtonKind::Compact,
            action_press_if(saved.editor().is_none(), on_action, SavedAction::NewView),
        )
    });
    let filters = saved_section(
        SavedKind::Filter,
        copy::PR_NAV_FILTERS,
        (saved, saved_on_top),
        Some(add_filter),
        saved_handlers,
    )
    .filter(|_| !view.local_only);
    let views = saved_section(
        SavedKind::View,
        copy::PR_NAV_VIEWS,
        (saved, saved_on_top),
        add_view,
        saved_handlers,
    )
    .filter(|_| !view.local_only);
    let PullRequestNavHandlers { on_multiplan, on_local, on_compose, on_programme, .. } = handlers;
    let local = local_bucket(&view, on_local);
    let programme_list = (!view.local_only || !view.programmes.is_empty())
        .then(|| programmes(&view, on_multiplan, on_compose, on_programme));
    surface(SurfaceVariant::Island)
        .flex_none()
        .h_full()
        .w(px(view.width_px))
        .debug_selector(|| PR_NAV_SELECTOR.to_owned())
        .child(
            layout::column(layout::LOOSE)
                .p_2()
                .size_full()
                .scroll_y(PR_SAVED_SCROLL_ID)
                .child(local)
                .children(programme_list)
                .children(filters)
                .children(views),
        )
}
