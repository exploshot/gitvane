use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, FocusHandle, SharedString, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, IconButtonKind, IconName, MouseDownHandler,
    SurfaceVariant, TextEditHandler, TooltipExt, badge, button, count_badge, heading, icon_button,
    input_field, meta_text, muted_text, skeleton_line, surface, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ADD_PREFIX, MULTIPLAN_ADD_PRS_ID, MULTIPLAN_BOARD_SELECTOR, MULTIPLAN_CREATE_ID,
    MULTIPLAN_EMPTY_SELECTOR, MULTIPLAN_GOAL_APPLY_ID, MULTIPLAN_GOAL_CANCEL_ID, MULTIPLAN_GOAL_ID,
    MULTIPLAN_GOAL_OPEN_ID, MULTIPLAN_GOAL_SELECTOR, MULTIPLAN_GRAPH_SELECTOR,
    MULTIPLAN_NEARBY_ROW_PREFIX, MULTIPLAN_NEARBY_SELECTOR, MULTIPLAN_NEXT_OPEN_PREFIX,
    MULTIPLAN_NEXT_SELECTOR, MULTIPLAN_NODE_PREFIX, MULTIPLAN_OPEN_PREFIX, MULTIPLAN_REFRESH_ID,
    MULTIPLAN_REPOSITORY_FILTER_PREFIX, MULTIPLAN_RETRY_ID, MULTIPLAN_SECTION_DEPENDENCIES_ID,
    MULTIPLAN_SECTION_OVERVIEW_ID, MULTIPLAN_SHOW_DEPENDENCIES_ID, MULTIPLAN_STACK_CANCEL_ID,
    MULTIPLAN_STACK_CHOICE_PREFIX, MULTIPLAN_STACK_OPEN_ID, MULTIPLAN_STACK_REPOSITORY_PREFIX,
    MULTIPLAN_TITLE_ID, MULTIPLAN_TOTALS_SELECTOR, MULTIPLAN_VIEW_SELECTOR,
    MULTIPLAN_WINDOW_APPLY_ID, MULTIPLAN_WINDOW_CHIP_ID, MULTIPLAN_WINDOW_DAY_PREFIX,
    MULTIPLAN_WINDOW_ENABLED_ID, MULTIPLAN_WINDOW_END_ID, MULTIPLAN_WINDOW_SELECTOR,
    MULTIPLAN_WINDOW_START_ID, MULTIPLAN_WINDOW_ZONE_ID, prefixed_id,
};
use crate::model::{
    CanvasBounds, MultiplanAnalysisView, MultiplanBoardView, MultiplanGraphNodeView,
    MultiplanGraphView, MultiplanLoad, MultiplanPopover, MultiplanSection, MultiplanTab, Rect,
    WindowField, stack_label,
};
use crate::molecules::{
    DropdownAlign, FlowNodeCard, centred_empty_state, dropdown_host, flow_node_card, inline_row,
    multiplan_queue_row, panel_header, selectable_tab, step_circle,
};
use crate::organisms::{CanvasHandler, canvas_layers, framed_canvas, visible_cards};
use crate::theme;

pub struct MultiplanHandlers<'a> {
    pub on_section: &'a dyn Fn(MultiplanSection) -> ClickHandler,
    pub on_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_retry: ClickHandler,
    pub on_title: TextEditHandler,
    pub on_title_enter: ActionHandler<()>,
    pub on_create: ClickHandler,
    pub on_stack_open: ClickHandler,
    pub on_stack_cancel: ClickHandler,
    pub on_stack_repository: &'a dyn Fn(&str) -> ClickHandler,
    pub on_stack_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub overview: OverviewHandlers<'a>,
}

pub struct OverviewHandlers<'a> {
    pub search: &'a Entity<InputState>,
    pub on_refresh: ClickHandler,
    pub on_add: &'a dyn Fn(&str) -> ClickHandler,
    pub on_goal_toggle: &'a dyn Fn() -> ClickHandler,
    pub on_goal_edit: TextEditHandler,
    pub on_goal_apply: ClickHandler,
    pub on_popover: &'a dyn Fn(MultiplanPopover) -> ClickHandler,
    pub on_popover_dismiss: &'a dyn Fn() -> MouseDownHandler,
    pub on_window_edit: &'a dyn Fn(WindowField) -> TextEditHandler,
    pub on_window_day: &'a dyn Fn(i32) -> ClickHandler,
    pub on_window_enabled: ClickHandler,
    pub on_window_apply: ClickHandler,
    pub on_repository_filter: &'a dyn Fn(&str) -> ClickHandler,
    pub canvas_bounds: &'a CanvasBounds,
    pub canvas_focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
}

fn section(title: &'static str, count: Option<String>) -> Div {
    surface(SurfaceVariant::Standard)
        .p_3()
        .gap_2()
        .child(panel_header(title).p_0().children(count.map(count_badge)))
}

fn queue_group(
    tab: &MultiplanTab,
    graph: &MultiplanGraphView,
    group: &MultiplanBoardView,
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> Div {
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
                graph.step_of(&row.id),
                group.action,
                (prefixed_id(MULTIPLAN_OPEN_PREFIX, &row.id), tab.picked_pr() == Some(&row.id)),
                on_pick(&row.id),
            )
        }))
}

fn work_queue(
    tab: &MultiplanTab,
    graph: &MultiplanGraphView,
    search: &Entity<InputState>,
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let total = tab.queue_total();
    let groups = tab.visible_board();
    let matching: usize = groups.iter().map(|group| group.rows.len()).sum();
    section(copy::MULTIPLAN_QUEUE, Some(copy::multiplan_matching(matching, total)))
        .debug_selector(|| MULTIPLAN_BOARD_SELECTOR.to_owned())
        .flex_1()
        .child(div().w(px(theme::MULTIPLAN_SEARCH_WIDTH_PX)).child(input_field(search)))
        .children(groups.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_MATCH)))
        .children(groups.iter().map(|group| queue_group(tab, graph, group, on_pick)))
}

fn do_next(
    view: &MultiplanAnalysisView,
    tab: &MultiplanTab,
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let lead = view.next.first().map(|next| {
        let id = &next.row.id;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(meta_text(next.row.meta.clone()))
            .child(SharedString::from(next.row.title.clone()))
            .child(muted_text(next.why.clone()))
            .child(div().flex().child(button(
                ButtonKind::Primary,
                prefixed_id(MULTIPLAN_NEXT_OPEN_PREFIX, id),
                next.action,
                true,
                on_pick(id),
            )))
    });
    let then = view.next.iter().skip(1).take(theme::MULTIPLAN_THEN_ROWS).map(|next| {
        let id = &next.row.id;
        multiplan_queue_row(
            &next.row,
            view.graph.step_of(id),
            None,
            (prefixed_id(MULTIPLAN_NEXT_OPEN_PREFIX, id), tab.picked_pr() == Some(id)),
            on_pick(id),
        )
    });
    section(copy::MULTIPLAN_NEXT, None)
        .debug_selector(|| MULTIPLAN_NEXT_SELECTOR.to_owned())
        .w(px(theme::MULTIPLAN_NEXT_WIDTH_PX))
        .flex_none()
        .children(view.next.is_empty().then(|| muted_text(copy::MULTIPLAN_NOTHING_NEXT)))
        .children(lead)
        .children((view.next.len() > 1).then(|| meta_text(copy::MULTIPLAN_THEN)))
        .children(then)
}

fn critical_path(line: &str, on_show: ClickHandler) -> Div {
    section(copy::MULTIPLAN_CRITICAL_PATH, None).child(muted_text(line.to_owned())).child(
        div().flex().child(button(
            ButtonKind::Ghost,
            MULTIPLAN_SHOW_DEPENDENCIES_ID,
            copy::MULTIPLAN_SHOW_DEPENDENCIES,
            true,
            on_show,
        )),
    )
}

fn repositories(tab: &MultiplanTab, on_filter: &dyn Fn(&str) -> ClickHandler) -> Div {
    let counts = tab.repository_counts();
    section(copy::MULTIPLAN_REPOSITORIES, Some(counts.len().to_string())).children(
        counts.into_iter().map(|(label, count)| {
            let kind = if tab.repository_filter() == Some(label.name.as_str()) {
                ButtonKind::Secondary
            } else {
                ButtonKind::Ghost
            };
            button(
                kind,
                prefixed_id(MULTIPLAN_REPOSITORY_FILTER_PREFIX, &label.name),
                copy::multiplan_dotted(&label.name, &count.to_string()),
                true,
                on_filter(&label.name),
            )
            .when_some(label.path, |chip, path| chip.hint(path))
        }),
    )
}

fn goal_line(
    tab: &MultiplanTab,
    on_toggle: &dyn Fn() -> ClickHandler,
    on_edit: TextEditHandler,
    on_apply: ClickHandler,
) -> Div {
    let busy = tab.busy();
    let row = inline_row().debug_selector(|| MULTIPLAN_GOAL_SELECTOR.to_owned());
    if !tab.goal_editing {
        let label =
            tab.saved_goal().map_or_else(|| copy::MULTIPLAN_GOAL_ADD.to_owned(), str::to_owned);
        return row.child(button(
            ButtonKind::Ghost,
            MULTIPLAN_GOAL_OPEN_ID,
            label,
            !busy,
            on_toggle(),
        ));
    }
    row.child(div().w(px(theme::MULTIPLAN_GOAL_FIELD_WIDTH_PX)).child(text_input(
        MULTIPLAN_GOAL_ID,
        tab.goal(),
        copy::MULTIPLAN_GOAL_PLACEHOLDER,
        on_edit,
    )))
    .child(button(
        ButtonKind::Secondary,
        MULTIPLAN_GOAL_APPLY_ID,
        copy::MULTIPLAN_GOAL_ACTION,
        !busy && tab.goal_changed(),
        on_apply,
    ))
    .child(button(
        ButtonKind::Ghost,
        MULTIPLAN_GOAL_CANCEL_ID,
        copy::MULTIPLAN_CANCEL,
        true,
        on_toggle(),
    ))
}

fn programme_page(
    view: &MultiplanAnalysisView,
    tab: &MultiplanTab,
    on_pick: &dyn Fn(&str) -> ClickHandler,
    on_section: &dyn Fn(MultiplanSection) -> ClickHandler,
    handlers: OverviewHandlers<'_>,
    on_stack: Option<ClickHandler>,
) -> Div {
    let empty = tab.section == MultiplanSection::Overview && tab.queue_total() == 0;
    let editor = (tab.popover == Some(MultiplanPopover::Window)).then(|| {
        window_editor(
            tab,
            handlers.on_window_edit,
            handlers.on_window_day,
            handlers.on_window_enabled,
            handlers.on_window_apply,
        )
        .into_any_element()
    });
    let on_popover = handlers.on_popover;
    let on_dismiss = handlers.on_popover_dismiss;
    let header = inline_row()
        .gap_3()
        .child(
            div()
                .min_w(px(theme::MULTIPLAN_TITLE_MIN_WIDTH_PX))
                .truncate()
                .child(heading(view.title.clone())),
        )
        .child(
            div()
                .flex_none()
                .debug_selector(|| MULTIPLAN_TOTALS_SELECTOR.to_owned())
                .child(muted_text(view.totals.clone())),
        )
        .child(div().flex_1())
        .child(section_tabs(tab, on_section))
        .child(window_chip(tab, on_popover(MultiplanPopover::Window), editor, on_dismiss()))
        .children((!tab.composing() && !empty).then(|| {
            add_popover(
                ButtonKind::Secondary,
                tab,
                on_popover(MultiplanPopover::Add),
                on_dismiss(),
                handlers.on_add,
            )
        }))
        .child(icon_button(
            MULTIPLAN_REFRESH_ID,
            IconName::RefreshCw,
            copy::MULTIPLAN_REFRESH_ACTION,
            IconButtonKind::Compact {
                enabled: tab.approval().is_some_and(|status| status.can_refresh),
            },
            handlers.on_refresh,
        ));
    let body = match tab.section {
        MultiplanSection::Overview if empty => empty_programme(
            on_stack,
            add_popover(
                ButtonKind::Primary,
                tab,
                on_popover(MultiplanPopover::Add),
                on_dismiss(),
                handlers.on_add,
            ),
        ),
        MultiplanSection::Overview => div()
            .flex()
            .items_start()
            .gap_3()
            .child(work_queue(tab, &view.graph, handlers.search, on_pick))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(do_next(view, tab, on_pick))
                    .children(view.graph.path_line.as_deref().map(|line| {
                        critical_path(line, on_section(MultiplanSection::Dependencies))
                    }))
                    .child(repositories(tab, handlers.on_repository_filter)),
            ),
        MultiplanSection::Dependencies => dependencies(
            &view.graph,
            tab,
            handlers.canvas_bounds,
            handlers.canvas_focus,
            handlers.on_canvas,
        ),
    };
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(header)
        .child(goal_line(
            tab,
            handlers.on_goal_toggle,
            handlers.on_goal_edit,
            handlers.on_goal_apply,
        ))
        .child(body)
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
        label_lines: theme::MULTIPLAN_LABEL_LINES,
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

fn dependencies(
    view: &MultiplanGraphView,
    tab: &MultiplanTab,
    bounds: &CanvasBounds,
    focus_handle: &FocusHandle,
    on_canvas: &CanvasHandler,
) -> Div {
    let scene = view.scene();
    let viewport = tab.canvas.viewport();
    let focus = tab.graph_focus();
    let cards = visible_cards(scene, viewport, |slot, rect| {
        let node = view.nodes().nth(slot)?;
        Some(graph_node(node, focus == Some(node.row.id.as_str()), rect, viewport.scale))
    });
    let body = canvas_layers(viewport, scene, None, cards, bounds, on_canvas, false)
        .child(legend(view.path_line.as_deref()));
    div()
        .debug_selector(|| MULTIPLAN_GRAPH_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .children(view.nodes().next().is_none().then(|| muted_text(copy::MULTIPLAN_GRAPH_EMPTY)))
        .children(view.cycle_line.clone().map(|line| badge(line, BadgeTone::Danger)))
        .child(
            framed_canvas(focus_handle, bounds, body, on_canvas)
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
            if tab.analysis().is_some() { ButtonKind::Secondary } else { ButtonKind::Primary },
            MULTIPLAN_CREATE_ID,
            copy::MULTIPLAN_ADD_PRS_ACTION,
            !tab.title.trim().is_empty() && !tab.busy(),
            on_create,
        ))
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_STACK_OPEN_ID,
            copy::MULTIPLAN_STACK_ACTION,
            true,
            on_stack,
        ))
}

fn empty_programme(on_stack: Option<ClickHandler>, add: Div) -> Div {
    centred_empty_state(
        IconName::Layers,
        copy::MULTIPLAN_PROGRAMME_EMPTY,
        copy::MULTIPLAN_PROGRAMME_EMPTY_DETAIL,
        MULTIPLAN_EMPTY_SELECTOR,
    )
    .children(on_stack.map(|on_stack| {
        inline_row().child(add).child(button(
            ButtonKind::Secondary,
            MULTIPLAN_STACK_OPEN_ID,
            copy::MULTIPLAN_STACK_ACTION,
            true,
            on_stack,
        ))
    }))
    .child(guide())
}

fn guide() -> Div {
    div().flex().flex_col().gap_2().children((1..).zip(copy::MULTIPLAN_GUIDE).map(
        |(number, (title, detail))| {
            inline_row()
                .child(step_circle(number))
                .child(div().flex().flex_col().child(title).child(meta_text(detail)))
        },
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
    section(copy::MULTIPLAN_STACK_ACTION, Some(repositories.len().to_string()))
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
                ButtonKind::Secondary,
                prefixed_id(MULTIPLAN_STACK_CHOICE_PREFIX, stack.id.as_str()),
                stack_label(stack),
                !tab.busy(),
                on_pick(stack.id.as_str()),
            )
        }))
        .child(button(
            ButtonKind::Ghost,
            MULTIPLAN_STACK_CANCEL_ID,
            copy::MULTIPLAN_CANCEL,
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
    let busy = tab.busy();
    let text_field = |field: WindowField, id: &'static str, placeholder: &'static str| {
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
                .child(text_field(
                    WindowField::Start,
                    MULTIPLAN_WINDOW_START_ID,
                    copy::MULTIPLAN_WINDOW_START_PLACEHOLDER,
                ))
                .child(text_field(
                    WindowField::End,
                    MULTIPLAN_WINDOW_END_ID,
                    copy::MULTIPLAN_WINDOW_END_PLACEHOLDER,
                ))
                .child(text_field(
                    WindowField::Zone,
                    MULTIPLAN_WINDOW_ZONE_ID,
                    copy::MULTIPLAN_WINDOW_ZONE_PLACEHOLDER,
                )),
        )
        .child(inline_row().children((0_i32..).zip(copy::MULTIPLAN_WEEKDAYS).map(
            |(day, label)| {
                let handler: ClickHandler = if busy { Box::new(|_, _, _| {}) } else { on_day(day) };
                selectable_tab(
                    prefixed_id(MULTIPLAN_WINDOW_DAY_PREFIX, &day.to_string()),
                    label,
                    tab.window_day(day),
                    handler,
                )
            },
        )))
        .child(
            inline_row()
                .child(toggle(MULTIPLAN_WINDOW_ENABLED_ID, tab.window_enabled(), !busy, on_enabled))
                .child(muted_text(copy::MULTIPLAN_WINDOW_ENABLED)),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_WINDOW_APPLY_ID,
            copy::MULTIPLAN_WINDOW_ACTION,
            !busy && tab.window_ready(),
            on_apply,
        ))
}

fn window_chip(
    tab: &MultiplanTab,
    on_open: ClickHandler,
    editor: Option<AnyElement>,
    on_dismiss: MouseDownHandler,
) -> Div {
    let chip = match tab.window() {
        Some(window) => button(
            ButtonKind::Secondary,
            MULTIPLAN_WINDOW_CHIP_ID,
            copy::multiplan_window(
                &window.local_start,
                window.local_end.as_deref(),
                &window.days,
                window.enabled,
            ),
            true,
            on_open,
        )
        .hint(window.zone.clone()),
        None => button(
            ButtonKind::Ghost,
            MULTIPLAN_WINDOW_CHIP_ID,
            copy::MULTIPLAN_SET_WINDOW,
            true,
            on_open,
        ),
    };
    dropdown_host(chip, editor, theme::MULTIPLAN_POPOVER_WIDTH_PX, DropdownAlign::Start, on_dismiss)
        .debug_selector(|| MULTIPLAN_WINDOW_SELECTOR.to_owned())
}

fn add_popover(
    kind: ButtonKind,
    tab: &MultiplanTab,
    on_open: ClickHandler,
    on_dismiss: MouseDownHandler,
    on_add: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let rows = tab.nearby();
    let panel = (tab.popover == Some(MultiplanPopover::Add)).then(|| {
        surface(SurfaceVariant::Standard)
            .debug_selector(|| MULTIPLAN_NEARBY_SELECTOR.to_owned())
            .p_3()
            .gap_2()
            .children(
                (tab.nearby_loaded && rows.is_empty())
                    .then(|| muted_text(copy::MULTIPLAN_NEARBY_EMPTY)),
            )
            .children(rows.iter().map(|(pr, repository)| {
                inline_row()
                    .id(prefixed_id(MULTIPLAN_NEARBY_ROW_PREFIX, &pr.id))
                    .child(meta_text(pr.key.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(pr.title.clone())),
                    )
                    .child(meta_text(repository.name.clone()).flex_none())
                    .child(button(
                        ButtonKind::Secondary,
                        prefixed_id(MULTIPLAN_ADD_PREFIX, &pr.id),
                        copy::MULTIPLAN_ADD_ACTION,
                        !tab.busy(),
                        on_add(&pr.id),
                    ))
                    .when_some(repository.path.clone(), |row, path| row.hint(path))
            }))
            .into_any_element()
    });
    dropdown_host(
        button(kind, MULTIPLAN_ADD_PRS_ID, copy::MULTIPLAN_ADD_PRS_ACTION, true, on_open),
        panel,
        theme::MULTIPLAN_POPOVER_WIDTH_PX,
        DropdownAlign::Start,
        on_dismiss,
    )
}

pub fn multiplan(tab: &MultiplanTab, handlers: MultiplanHandlers<'_>) -> Div {
    let failed = if tab.current().is_some() {
        copy::MULTIPLAN_LOAD_FAILED
    } else {
        copy::MULTIPLAN_LIST_FAILED
    };
    let (form_stack, page_stack) = if tab.composing() {
        (Some(handlers.on_stack_open), None)
    } else {
        (None, Some(handlers.on_stack_open))
    };
    let body = match tab.load {
        MultiplanLoad::Idle => div(),
        MultiplanLoad::Failed => {
            inline_row().child(badge(failed, BadgeTone::Danger)).child(button(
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
            .children(form_stack.map(|on_stack| {
                let form = create_form(
                    tab,
                    handlers.on_title,
                    &handlers.on_title_enter,
                    handlers.on_create,
                    on_stack,
                );
                if tab.is_empty() {
                    centred_empty_state(
                        IconName::Layers,
                        copy::MULTIPLAN_EMPTY,
                        copy::MULTIPLAN_EMPTY_DETAIL,
                        MULTIPLAN_EMPTY_SELECTOR,
                    )
                    .child(form)
                    .child(guide())
                } else {
                    form
                }
            }))
            .children(tab.stack_pick_open().then(|| {
                stack_picker(
                    tab,
                    handlers.on_stack_repository,
                    handlers.on_stack_pick,
                    handlers.on_stack_cancel,
                )
            }))
            .children(tab.analysis().map(|view| {
                programme_page(
                    view,
                    tab,
                    handlers.on_pick,
                    handlers.on_section,
                    handlers.overview,
                    page_stack,
                )
            })),
    };
    div()
        .debug_selector(|| MULTIPLAN_VIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(body)
}
