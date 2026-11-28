use gpui::prelude::*;
use gpui::{Div, Entity, FocusHandle, SharedString, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, IconName, MouseDownHandler, SurfaceVariant,
    TextEditHandler, badge, button, count_badge, heading, input_field, meta_text, muted_text,
    section_title, skeleton_line, surface, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ADD_PREFIX, MULTIPLAN_ADD_PRS_ID, MULTIPLAN_BOARD_SELECTOR, MULTIPLAN_CREATE_ID,
    MULTIPLAN_EMPTY_SELECTOR, MULTIPLAN_GOAL_APPLY_ID, MULTIPLAN_GOAL_ID, MULTIPLAN_GOAL_OPEN_ID,
    MULTIPLAN_GOAL_SELECTOR, MULTIPLAN_GRAPH_SELECTOR, MULTIPLAN_NEARBY_SELECTOR,
    MULTIPLAN_NEARBY_TOGGLE_ID, MULTIPLAN_NEXT_OPEN_PREFIX, MULTIPLAN_NEXT_SELECTOR,
    MULTIPLAN_NODE_PREFIX, MULTIPLAN_OPEN_PREFIX, MULTIPLAN_REFRESH_ID,
    MULTIPLAN_REPOSITORY_FILTER_PREFIX, MULTIPLAN_RETRY_ID, MULTIPLAN_SECTION_DEPENDENCIES_ID,
    MULTIPLAN_SECTION_OVERVIEW_ID, MULTIPLAN_STACK_CANCEL_ID, MULTIPLAN_STACK_CHOICE_PREFIX,
    MULTIPLAN_STACK_EMPTY_ID, MULTIPLAN_STACK_ID, MULTIPLAN_STACK_REPOSITORY_PREFIX,
    MULTIPLAN_TITLE_ID, MULTIPLAN_TOTALS_SELECTOR, MULTIPLAN_VIEW_SELECTOR,
    MULTIPLAN_WINDOW_APPLY_ID, MULTIPLAN_WINDOW_CHIP_ID, MULTIPLAN_WINDOW_DAY_PREFIX,
    MULTIPLAN_WINDOW_ENABLED_ID, MULTIPLAN_WINDOW_END_ID, MULTIPLAN_WINDOW_SELECTOR,
    MULTIPLAN_WINDOW_START_ID, MULTIPLAN_WINDOW_ZONE_ID, prefixed_id,
};
use crate::model::{
    CanvasBounds, MultiplanAnalysisView, MultiplanBoardView, MultiplanGraphNodeView,
    MultiplanGraphView, MultiplanLoad, MultiplanSection, MultiplanTab, Rect, Viewport, WindowField,
    stack_label,
};
use crate::molecules::{
    DropdownAlign, FlowNodeCard, centred_empty_state, dropdown_host, flow_node_card, inline_row,
    multiplan_queue_row, multiplan_repository_label, multiplan_section, selectable_tab,
};
use crate::organisms::{CanvasHandler, canvas_layers, framed_canvas, visible_cards};
use crate::theme;

pub struct MultiplanHandlers<'a> {
    pub on_section: &'a dyn Fn(MultiplanSection) -> ClickHandler,
    pub on_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_refresh: ClickHandler,
    pub on_retry: ClickHandler,
    pub on_title: TextEditHandler,
    pub on_title_enter: ActionHandler<()>,
    pub on_create: ClickHandler,
    pub on_add: &'a dyn Fn(&str) -> ClickHandler,
    pub search: &'a Entity<InputState>,
    pub on_goal_open: ClickHandler,
    pub on_goal_edit: TextEditHandler,
    pub on_goal_apply: ClickHandler,
    pub on_window_open: ClickHandler,
    pub on_window_dismiss: MouseDownHandler,
    pub on_window_edit: &'a dyn Fn(WindowField) -> TextEditHandler,
    pub on_window_day: &'a dyn Fn(i32) -> ClickHandler,
    pub on_window_enabled: ClickHandler,
    pub on_window_apply: ClickHandler,
    pub on_repository_filter: &'a dyn Fn(&str) -> ClickHandler,
    pub on_stack_open: &'a dyn Fn() -> ClickHandler,
    pub on_stack_cancel: ClickHandler,
    pub on_stack_repository: &'a dyn Fn(&str) -> ClickHandler,
    pub on_stack_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_nearby_toggle: &'a dyn Fn() -> ClickHandler,
    pub canvas_bounds: &'a CanvasBounds,
    pub canvas_focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
}

struct GoalEdit {
    on_open: ClickHandler,
    on_edit: TextEditHandler,
    on_apply: ClickHandler,
}

struct WindowEdit<'a> {
    on_open: ClickHandler,
    on_dismiss: MouseDownHandler,
    on_edit: &'a dyn Fn(WindowField) -> TextEditHandler,
    on_day: &'a dyn Fn(i32) -> ClickHandler,
    on_enabled: ClickHandler,
    on_apply: ClickHandler,
}

struct HeaderEdits<'a> {
    goal: GoalEdit,
    window: WindowEdit<'a>,
}

fn guide() -> Div {
    div().flex().flex_wrap().justify_center().gap_4().children(
        copy::MULTIPLAN_GUIDE_STEPS.iter().enumerate().map(|(index, (title, detail))| {
            div()
                .w(px(theme::MULTIPLAN_STEP_WIDTH_PX))
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::numbered_step_title(index + 1, title)))
                .child(muted_text(*detail))
        }),
    )
}

fn queue_group(group: &MultiplanBoardView, on_pick: &dyn Fn(&str) -> ClickHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            inline_row()
                .child(badge(group.title.clone(), group.tone))
                .child(count_badge(group.rows.len().to_string())),
        )
        .children(group.rows.iter().map(|row| {
            multiplan_queue_row(
                row,
                (group.action, ButtonKind::Secondary),
                prefixed_id(MULTIPLAN_OPEN_PREFIX, &row.id),
                on_pick(&row.id),
            )
        }))
}

fn work_queue(
    tab: &MultiplanTab,
    search: &Entity<InputState>,
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let total = tab.queue_total();
    let groups = tab.visible_board();
    let matching: usize = groups.iter().map(|group| group.rows.len()).sum();
    multiplan_section(copy::MULTIPLAN_QUEUE, copy::multiplan_matching(matching, total))
        .debug_selector(|| MULTIPLAN_BOARD_SELECTOR.to_owned())
        .flex_1()
        .child(div().w(px(theme::MULTIPLAN_SEARCH_WIDTH_PX)).child(input_field(search)))
        .children((total == 0).then(|| muted_text(copy::MULTIPLAN_NO_PRS)))
        .children((total > 0 && groups.is_empty()).then(|| muted_text(copy::MULTIPLAN_NO_MATCH)))
        .children(groups.iter().map(|group| queue_group(group, on_pick)))
}

fn do_next(view: &MultiplanAnalysisView, on_pick: &dyn Fn(&str) -> ClickHandler) -> Div {
    multiplan_section(copy::MULTIPLAN_NEXT, view.next.len().to_string())
        .debug_selector(|| MULTIPLAN_NEXT_SELECTOR.to_owned())
        .w(px(theme::MULTIPLAN_NEXT_WIDTH_PX))
        .flex_none()
        .children(view.next.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_RANKED)))
        .children(view.next.iter().map(|next| {
            let kind = if next.rank == 1 { ButtonKind::Primary } else { ButtonKind::Secondary };
            div().flex().flex_col().gap_1().child(muted_text(next.reason_line.clone())).child(
                inline_row()
                    .child(
                        div()
                            .flex_none()
                            .w(px(theme::MULTIPLAN_RANK_BADGE_WIDTH_PX))
                            .child(badge(next.rank.to_string(), BadgeTone::Accent)),
                    )
                    .child(div().flex_1().min_w_0().child(multiplan_queue_row(
                        &next.row,
                        (next.action, kind),
                        prefixed_id(MULTIPLAN_NEXT_OPEN_PREFIX, &next.row.id),
                        on_pick(&next.row.id),
                    ))),
            )
        }))
}

fn critical_path(line: &str) -> Div {
    surface(SurfaceVariant::Standard)
        .p_3()
        .gap_2()
        .child(section_title(copy::MULTIPLAN_CRITICAL_PATH))
        .child(muted_text(line.to_owned()))
}

fn repositories(tab: &MultiplanTab, on_filter: &dyn Fn(&str) -> ClickHandler) -> Div {
    let counts = tab.repository_counts();
    multiplan_section(copy::MULTIPLAN_REPOSITORIES, counts.len().to_string()).children(
        counts.into_iter().map(|(name, count)| {
            let kind = if tab.repository_filter() == Some(name.as_str()) {
                ButtonKind::Secondary
            } else {
                ButtonKind::Ghost
            };
            let handler = on_filter(&name);
            button(
                kind,
                prefixed_id(MULTIPLAN_REPOSITORY_FILTER_PREFIX, &name),
                format!("{name} · {count}"),
                true,
                handler,
            )
        }),
    )
}

fn goal_line(tab: &MultiplanTab, GoalEdit { on_open, on_edit, on_apply }: GoalEdit) -> Div {
    let editing = tab.goal_editing;
    let read_label = if tab.goal().is_empty() {
        SharedString::from(copy::MULTIPLAN_GOAL_ADD)
    } else {
        SharedString::from(tab.goal().to_owned())
    };
    inline_row()
        .debug_selector(|| MULTIPLAN_GOAL_SELECTOR.to_owned())
        .children((!editing).then(|| {
            button(ButtonKind::Ghost, MULTIPLAN_GOAL_OPEN_ID, read_label, !tab.busy(), on_open)
        }))
        .children(editing.then(|| {
            div().w(px(theme::MULTIPLAN_GOAL_FIELD_WIDTH_PX)).child(text_input(
                MULTIPLAN_GOAL_ID,
                tab.goal(),
                copy::MULTIPLAN_GOAL_PLACEHOLDER,
                on_edit,
            ))
        }))
        .children(editing.then(|| {
            button(
                ButtonKind::Secondary,
                MULTIPLAN_GOAL_APPLY_ID,
                copy::MULTIPLAN_GOAL_ACTION,
                !tab.busy() && tab.goal_changed(),
                on_apply,
            )
        }))
}

fn overview_page(
    view: &MultiplanAnalysisView,
    tab: &MultiplanTab,
    search: &Entity<InputState>,
    on_pick: &dyn Fn(&str) -> ClickHandler,
    on_refresh: ClickHandler,
    HeaderEdits { goal, window }: HeaderEdits<'_>,
    on_repository_filter: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let title_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(heading(view.title.clone()))
        .child(
            div()
                .debug_selector(|| MULTIPLAN_TOTALS_SELECTOR.to_owned())
                .child(muted_text(view.totals.clone())),
        )
        .child(window_chip(tab, window))
        .children(tab.approval().map(|status| {
            inline_row().child(muted_text(status.counts.clone())).child(button(
                ButtonKind::Secondary,
                MULTIPLAN_REFRESH_ID,
                copy::MULTIPLAN_REFRESH_ACTION,
                status.can_refresh,
                on_refresh,
            ))
        }));
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(div().flex().flex_col().gap_2().child(title_row).child(goal_line(tab, goal)))
        .child(div().flex().items_start().gap_3().child(work_queue(tab, search, on_pick)).child({
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(do_next(view, on_pick))
                .children(view.graph.path_line.as_deref().map(critical_path))
                .child(repositories(tab, on_repository_filter))
        }))
}

fn graph_node(node: &MultiplanGraphNodeView, focused: bool, rect: Rect, scale: f32) -> Div {
    let palette = theme::palette();
    flow_node_card(&FlowNodeCard {
        selector: prefixed_id(MULTIPLAN_NODE_PREFIX, &node.row.id),
        kind: &node.row.key,
        label: &node.row.title,
        meta: node.row.repository.name.clone(),
        accent: if node.on_path { palette.accent } else { palette.text_muted },
        bar: node.on_path,
        rect,
        selected: focused,
        state: node.row.pills.first().map(|pill| (pill.tone, pill.label.as_str())),
        scale,
    })
}

fn legend(path_line: Option<&str>) -> Div {
    let palette = theme::palette();
    let stroke = |width: f32, colour: u32| {
        div().w(px(width)).h(px(theme::CANVAS_EDGE_WIDTH_PX)).bg(rgb(colour))
    };
    let (dash, gap) = theme::MULTIPLAN_RELATES_DASH_PX;
    let dashed = div()
        .flex()
        .gap(px(gap))
        .children((0..theme::MULTIPLAN_LEGEND_DASHES).map(|_| stroke(dash, palette.text_faint)));
    let entry =
        |swatch: Div, label: SharedString| inline_row().child(swatch).child(meta_text(label));
    surface(SurfaceVariant::Island)
        .absolute()
        .left(px(theme::CANVAS_CONTROL_MARGIN_PX))
        .bottom(px(theme::CANVAS_CONTROL_MARGIN_PX))
        .p_2()
        .flex_row()
        .gap_3()
        .child(entry(
            stroke(theme::MULTIPLAN_LEGEND_SWATCH_PX, palette.text_faint),
            copy::MULTIPLAN_LEGEND_MUST.into(),
        ))
        .child(entry(dashed, copy::MULTIPLAN_LEGEND_RELATED.into()))
        .children(path_line.map(|line| {
            entry(stroke(theme::MULTIPLAN_LEGEND_SWATCH_PX, palette.accent), line.to_owned().into())
        }))
}

struct GraphCanvasProps<'a> {
    viewport: &'a Viewport,
    bounds: &'a CanvasBounds,
    focus: &'a FocusHandle,
    on_canvas: &'a CanvasHandler,
}

fn dependencies(
    view: &MultiplanGraphView,
    focus: Option<&str>,
    canvas: GraphCanvasProps<'_>,
) -> Div {
    let scene = view.scene();
    let cards = visible_cards(scene, canvas.viewport, |slot, rect| {
        let node = view.nodes().nth(slot)?;
        Some(graph_node(node, focus == Some(node.row.id.as_str()), rect, canvas.viewport.scale))
    });
    let body =
        canvas_layers(canvas.viewport, scene, None, cards, canvas.bounds, canvas.on_canvas, false)
            .child(legend(view.path_line.as_deref()));
    div()
        .debug_selector(|| MULTIPLAN_GRAPH_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .children(view.nodes().next().is_none().then(|| muted_text(copy::MULTIPLAN_GRAPH_EMPTY)))
        .children(view.cycle_line.clone().map(|line| badge(line, BadgeTone::Danger)))
        .child(
            framed_canvas(canvas.focus, canvas.bounds, body, canvas.on_canvas)
                .min_w_0()
                .h(px(theme::MULTIPLAN_GRAPH_HEIGHT_PX)),
        )
}

fn section_tabs(tab: &MultiplanTab, on_section: &dyn Fn(MultiplanSection) -> ClickHandler) -> Div {
    let sections = [
        (
            MultiplanSection::Overview,
            MULTIPLAN_SECTION_OVERVIEW_ID,
            copy::MULTIPLAN_SECTION_OVERVIEW,
        ),
        (
            MultiplanSection::Dependencies,
            MULTIPLAN_SECTION_DEPENDENCIES_ID,
            copy::MULTIPLAN_SECTION_DEPENDENCIES,
        ),
    ];
    div().flex().gap_2().children(sections.into_iter().map(|(section, id, label)| {
        selectable_tab(id.into(), label, tab.section == section, on_section(section))
    }))
}

fn create_form(
    tab: &MultiplanTab,
    on_title: TextEditHandler,
    on_enter: &ActionHandler<()>,
    on_create: ClickHandler,
    on_stack: ClickHandler,
    on_add: ClickHandler,
) -> Div {
    inline_row()
        .child(
            div().w(px(theme::MULTIPLAN_NAME_FIELD_WIDTH_PX)).child(
                text_input(
                    MULTIPLAN_TITLE_ID,
                    &tab.title,
                    copy::MULTIPLAN_NAME_PLACEHOLDER,
                    on_title,
                )
                .on_enter_action(on_enter, ()),
            ),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_CREATE_ID,
            copy::MULTIPLAN_CREATE_ACTION,
            !tab.title.trim().is_empty() && !tab.busy(),
            on_create,
        ))
        .child(button(
            ButtonKind::Primary,
            MULTIPLAN_ADD_PRS_ID,
            copy::MULTIPLAN_ADD_PRS_ACTION,
            true,
            on_add,
        ))
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_STACK_EMPTY_ID,
            copy::MULTIPLAN_STACK_ACTION,
            true,
            on_stack,
        ))
}

fn stack_picker(
    tab: &MultiplanTab,
    on_repository: &dyn Fn(&str) -> ClickHandler,
    on_pick: &dyn Fn(&str) -> ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let repositories = tab.stack_repositories();
    let choices = tab.stack_choices();
    multiplan_section(copy::MULTIPLAN_STACK_ACTION, repositories.len().to_string())
        .children(
            repositories.is_empty().then(|| muted_text(copy::MULTIPLAN_STACK_NO_REPOSITORIES)),
        )
        .children(repositories.iter().map(|path| {
            button(
                ButtonKind::Secondary,
                prefixed_id(MULTIPLAN_STACK_REPOSITORY_PREFIX, path),
                path.clone(),
                true,
                on_repository(path),
            )
        }))
        .children(
            choices
                .is_some_and(|stacks| stacks.is_empty())
                .then(|| muted_text(copy::MULTIPLAN_STACK_NO_STACKS)),
        )
        .children(choices.into_iter().flatten().map(|stack| {
            button(
                ButtonKind::Primary,
                prefixed_id(MULTIPLAN_STACK_CHOICE_PREFIX, stack.id.as_str()),
                stack_label(stack),
                !tab.busy(),
                on_pick(stack.id.as_str()),
            )
        }))
        .child(button(
            ButtonKind::Ghost,
            MULTIPLAN_STACK_CANCEL_ID,
            copy::MULTIPLAN_STACK_CANCEL,
            true,
            on_cancel,
        ))
}

fn window_editor(
    tab: &MultiplanTab,
    on_edit: &dyn Fn(WindowField) -> TextEditHandler,
    on_day: &dyn Fn(i32) -> ClickHandler,
    on_enabled: ClickHandler,
    on_apply: ClickHandler,
) -> Div {
    let field = |field: WindowField, id: &'static str, placeholder: &'static str| {
        div().w(px(theme::MULTIPLAN_WINDOW_FIELD_WIDTH_PX)).child(text_input(
            id,
            tab.window_field(field),
            placeholder,
            on_edit(field),
        ))
    };
    surface(SurfaceVariant::Standard)
        .p_3()
        .gap_2()
        .child(
            inline_row()
                .child(field(
                    WindowField::Start,
                    MULTIPLAN_WINDOW_START_ID,
                    copy::MULTIPLAN_WINDOW_START_PLACEHOLDER,
                ))
                .child(field(
                    WindowField::End,
                    MULTIPLAN_WINDOW_END_ID,
                    copy::MULTIPLAN_WINDOW_END_PLACEHOLDER,
                ))
                .child(field(
                    WindowField::Zone,
                    MULTIPLAN_WINDOW_ZONE_ID,
                    copy::MULTIPLAN_WINDOW_ZONE_PLACEHOLDER,
                )),
        )
        .child(inline_row().children((0_i32..).zip(copy::MULTIPLAN_WEEKDAYS).map(
            |(day, label)| {
                selectable_tab(
                    prefixed_id(MULTIPLAN_WINDOW_DAY_PREFIX, &day.to_string()),
                    label,
                    tab.window_day(day),
                    on_day(day),
                )
            },
        )))
        .child(
            inline_row()
                .child(toggle(
                    MULTIPLAN_WINDOW_ENABLED_ID,
                    tab.window_enabled(),
                    !tab.busy(),
                    on_enabled,
                ))
                .child(muted_text(copy::MULTIPLAN_WINDOW_ENABLED)),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_WINDOW_APPLY_ID,
            copy::MULTIPLAN_WINDOW_ACTION,
            !tab.busy() && tab.window_ready(),
            on_apply,
        ))
}

fn window_chip(
    tab: &MultiplanTab,
    WindowEdit { on_open, on_dismiss, on_edit, on_day, on_enabled, on_apply }: WindowEdit<'_>,
) -> Div {
    let line = match tab.window() {
        Some(window) => copy::multiplan_window(&window.local_start, &window.zone, window.enabled),
        None => copy::MULTIPLAN_NO_WINDOW.to_owned(),
    };
    let open = tab.window_open;
    dropdown_host(
        button(ButtonKind::Secondary, MULTIPLAN_WINDOW_CHIP_ID, line, true, on_open),
        open.then(|| window_editor(tab, on_edit, on_day, on_enabled, on_apply).into_any_element()),
        theme::MULTIPLAN_WINDOW_POPOVER_WIDTH_PX,
        DropdownAlign::Start,
        on_dismiss,
    )
    .debug_selector(|| MULTIPLAN_WINDOW_SELECTOR.to_owned())
}

fn nearby(
    tab: &MultiplanTab,
    on_add: &dyn Fn(&str) -> ClickHandler,
    on_toggle: ClickHandler,
) -> Div {
    let rows = tab.nearby();
    let open = tab.nearby_open;
    let label = if open { copy::MULTIPLAN_NEARBY_HIDE } else { copy::MULTIPLAN_NEARBY_SHOW };
    multiplan_section(copy::MULTIPLAN_NEARBY, rows.len().to_string())
        .debug_selector(|| MULTIPLAN_NEARBY_SELECTOR.to_owned())
        .child(button(ButtonKind::Secondary, MULTIPLAN_NEARBY_TOGGLE_ID, label, true, on_toggle))
        .children(
            (open && tab.nearby_loaded && rows.is_empty())
                .then(|| muted_text(copy::MULTIPLAN_NEARBY_EMPTY)),
        )
        .children(rows.into_iter().filter(|_| open).map(|(pr, repository)| {
            inline_row()
                .child(meta_text(pr.key.clone()))
                .child(
                    div().flex_1().min_w_0().truncate().child(SharedString::from(pr.title.clone())),
                )
                .child(multiplan_repository_label(&repository))
                .child(button(
                    ButtonKind::Secondary,
                    prefixed_id(MULTIPLAN_ADD_PREFIX, &pr.id),
                    copy::MULTIPLAN_ADD_ACTION,
                    !tab.busy(),
                    on_add(&pr.id),
                ))
        }))
}

pub fn multiplan(tab: &MultiplanTab, handlers: MultiplanHandlers<'_>) -> Div {
    let on_title = handlers.on_title;
    let on_title_enter = handlers.on_title_enter;
    let on_create = handlers.on_create;
    let overview = tab.section == MultiplanSection::Overview;
    let body = match tab.load {
        MultiplanLoad::Idle => div(),
        MultiplanLoad::Failed => {
            inline_row().child(badge(copy::MULTIPLAN_LIST_FAILED, BadgeTone::Danger)).child(button(
                ButtonKind::Secondary,
                MULTIPLAN_RETRY_ID,
                copy::MULTIPLAN_RETRY_ACTION,
                true,
                handlers.on_retry,
            ))
        }
        MultiplanLoad::Loading => div().flex().flex_col().gap_2().children(
            (0..theme::MULTIPLAN_SKELETON_ROWS)
                .map(|_| skeleton_line(theme::MULTIPLAN_SKELETON_WIDTH_FRACTION)),
        ),
        MultiplanLoad::Loaded => div()
            .flex()
            .flex_col()
            .gap_3()
            .children(tab.is_empty().then(|| {
                centred_empty_state(
                    IconName::Layers,
                    copy::MULTIPLAN_EMPTY,
                    copy::MULTIPLAN_EMPTY_DETAIL,
                    MULTIPLAN_EMPTY_SELECTOR,
                )
                .child(create_form(
                    tab,
                    on_title,
                    &on_title_enter,
                    on_create,
                    (handlers.on_stack_open)(),
                    (handlers.on_nearby_toggle)(),
                ))
                .child(guide())
            }))
            .children((!tab.is_empty()).then(|| {
                div().flex().child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_STACK_ID,
                    copy::MULTIPLAN_STACK_ACTION,
                    true,
                    (handlers.on_stack_open)(),
                ))
            }))
            .children(tab.stack_pick_open().then(|| {
                stack_picker(
                    tab,
                    handlers.on_stack_repository,
                    handlers.on_stack_pick,
                    handlers.on_stack_cancel,
                )
            }))
            .children(tab.analysis().map(|_| section_tabs(tab, handlers.on_section)))
            .children(tab.analysis().filter(|_| !overview).map(|view| {
                dependencies(
                    &view.graph,
                    tab.graph_focus(),
                    GraphCanvasProps {
                        viewport: tab.canvas.viewport(),
                        bounds: handlers.canvas_bounds,
                        focus: handlers.canvas_focus,
                        on_canvas: handlers.on_canvas,
                    },
                )
            }))
            .children(tab.analysis().filter(|_| overview).map(|view| {
                overview_page(
                    view,
                    tab,
                    handlers.search,
                    handlers.on_pick,
                    handlers.on_refresh,
                    HeaderEdits {
                        goal: GoalEdit {
                            on_open: handlers.on_goal_open,
                            on_edit: handlers.on_goal_edit,
                            on_apply: handlers.on_goal_apply,
                        },
                        window: WindowEdit {
                            on_open: handlers.on_window_open,
                            on_dismiss: handlers.on_window_dismiss,
                            on_edit: handlers.on_window_edit,
                            on_day: handlers.on_window_day,
                            on_enabled: handlers.on_window_enabled,
                            on_apply: handlers.on_window_apply,
                        },
                    },
                    handlers.on_repository_filter,
                )
            }))
            .children(
                tab.analysis()
                    .filter(|_| overview)
                    .map(|_| nearby(tab, handlers.on_add, (handlers.on_nearby_toggle)())),
            ),
    };
    div()
        .debug_selector(|| MULTIPLAN_VIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(body)
}
