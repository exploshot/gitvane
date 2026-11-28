use gpui::prelude::*;
use gpui::{Div, Entity, FocusHandle, SharedString, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, IconName, SurfaceVariant, TextEditHandler,
    badge, badge_scaled, button, count_badge, heading, input_field, meta_text, muted_text,
    section_title, surface, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_APPROVAL_SELECTOR, MULTIPLAN_APPROVE_ID, MULTIPLAN_BOARD_SELECTOR,
    MULTIPLAN_CLOSE_ID, MULTIPLAN_CONFIRM_ID, MULTIPLAN_CREATE_ID, MULTIPLAN_EMPTY_SELECTOR,
    MULTIPLAN_GOAL_APPLY_ID, MULTIPLAN_GOAL_ID, MULTIPLAN_GOAL_SELECTOR, MULTIPLAN_GRAPH_SELECTOR,
    MULTIPLAN_HINT_SELECTOR, MULTIPLAN_NEARBY_SELECTOR, MULTIPLAN_NEARBY_TOGGLE_ID,
    MULTIPLAN_NEXT_ID, MULTIPLAN_NEXT_SELECTOR, MULTIPLAN_PREVIOUS_ID, MULTIPLAN_REFRESH_ID,
    MULTIPLAN_SECTION_DEPENDENCIES_ID, MULTIPLAN_SECTION_OVERVIEW_ID, MULTIPLAN_STACK_CANCEL_ID,
    MULTIPLAN_STACK_EMPTY_ID, MULTIPLAN_STACK_ID, MULTIPLAN_START_ID, MULTIPLAN_SUMMARY_SELECTOR,
    MULTIPLAN_TITLE_ID, MULTIPLAN_TOTALS_SELECTOR, MULTIPLAN_VIEW_SELECTOR,
    MULTIPLAN_WINDOW_APPLY_ID, MULTIPLAN_WINDOW_DAYS_ID, MULTIPLAN_WINDOW_ENABLED_ID,
    MULTIPLAN_WINDOW_END_ID, MULTIPLAN_WINDOW_SELECTOR, MULTIPLAN_WINDOW_START_ID,
    MULTIPLAN_WINDOW_ZONE_ID, multiplan_add_id, multiplan_next_open_id, multiplan_node_id,
    multiplan_open_id, multiplan_stack_choice_id, multiplan_stack_repository_id,
    multiplan_switch_id,
};
use crate::model::{
    CULL_MARGIN_PX, CanvasBounds, MultiplanAnalysisView, MultiplanApprovalView, MultiplanBoardView,
    MultiplanGraphNodeView, MultiplanGraphView, MultiplanLoad, MultiplanNearbyView,
    MultiplanSection, MultiplanSummaryView, MultiplanTab, QuestionAction, Rect, Viewport,
    WindowField, stack_label, visible_indices,
};
use crate::molecules::{
    centred_empty_state, multiplan_board_row, multiplan_rank_row, multiplan_row, multiplan_section,
};
use crate::organisms::multiplan_panel::{PanelHandlers, multiplan_panel};
use crate::organisms::{CanvasHandler, canvas_frame, canvas_layers};
use crate::theme;

pub struct MultiplanHandlers<'a> {
    pub on_select: &'a dyn Fn(&str) -> ClickHandler,
    pub on_section: &'a dyn Fn(MultiplanSection) -> ClickHandler,
    pub on_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_confirm: ClickHandler,
    pub on_approve: ClickHandler,
    pub on_start: ClickHandler,
    pub on_refresh: ClickHandler,
    pub on_action: &'a dyn Fn(QuestionAction) -> ClickHandler,
    pub on_note: TextEditHandler,
    pub on_mark_read: ClickHandler,
    pub on_title: TextEditHandler,
    pub on_title_enter: ActionHandler<()>,
    pub on_create: ClickHandler,
    pub on_add: &'a dyn Fn(&str) -> ClickHandler,
    pub search: &'a Entity<InputState>,
    pub on_close: ClickHandler,
    pub on_goal_edit: TextEditHandler,
    pub on_goal_apply: ClickHandler,
    pub on_window_edit: &'a dyn Fn(WindowField) -> TextEditHandler,
    pub on_window_enabled: ClickHandler,
    pub on_window_apply: ClickHandler,
    pub on_stack_open: &'a dyn Fn() -> ClickHandler,
    pub on_stack_cancel: ClickHandler,
    pub on_stack_repository: &'a dyn Fn(&str) -> ClickHandler,
    pub on_stack_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_nearby_toggle: ClickHandler,
    pub canvas_bounds: &'a CanvasBounds,
    pub canvas_focus: &'a FocusHandle,
    pub on_canvas: &'a CanvasHandler,
}

struct GoalEdit {
    on_edit: TextEditHandler,
    on_apply: ClickHandler,
}

struct WindowEdit<'a> {
    on_edit: &'a dyn Fn(WindowField) -> TextEditHandler,
    on_enabled: ClickHandler,
    on_apply: ClickHandler,
}

struct HeaderEdits<'a> {
    goal: GoalEdit,
    window: WindowEdit<'a>,
}

struct ApprovalHandlers {
    on_confirm: ClickHandler,
    on_approve: ClickHandler,
    on_start: ClickHandler,
}

fn guide_step(number: usize, title: &'static str, detail: &'static str) -> Div {
    div()
        .w(px(theme::MULTIPLAN_STEP_WIDTH_PX))
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::numbered_step_title(number, title)))
        .child(muted_text(detail))
}

fn guide() -> Div {
    div().flex().flex_wrap().justify_center().gap_4().children(
        copy::MULTIPLAN_GUIDE_STEPS
            .iter()
            .enumerate()
            .map(|(index, (title, detail))| guide_step(index + 1, title, detail)),
    )
}

fn queue_group(group: &MultiplanBoardView, on_pick: &dyn Fn(&str) -> ClickHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(group.title.clone(), group.tone))
                .child(count_badge(group.rows.len().to_string())),
        )
        .children(group.rows.iter().map(|row| {
            multiplan_board_row(row, group.action, multiplan_open_id(&row.id), on_pick(&row.id))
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
            multiplan_rank_row(next, multiplan_next_open_id(&next.row.id), on_pick(&next.row.id))
        }))
}

fn header(
    view: &MultiplanAnalysisView,
    tab: &MultiplanTab,
    approval: Option<&MultiplanApprovalView>,
    on_refresh: ClickHandler,
    edits: HeaderEdits<'_>,
) -> Div {
    let HeaderEdits { goal: goal_edit, window: window_edit } = edits;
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
        .child(window_line(tab, window_edit))
        .children(approval.map(|approval| {
            div().flex().items_center().gap_2().child(muted_text(approval.counts.clone())).child(
                button(
                    ButtonKind::Secondary,
                    MULTIPLAN_REFRESH_ID,
                    copy::MULTIPLAN_REFRESH_ACTION,
                    approval.can_refresh,
                    move |event, window, cx| on_refresh(event, window, cx),
                ),
            )
        }));
    div().flex().flex_col().gap_2().child(title_row).child(goal_line(tab, goal_edit))
}

fn goal_line(tab: &MultiplanTab, edit: GoalEdit) -> Div {
    let GoalEdit { on_edit, on_apply } = edit;
    div()
        .debug_selector(|| MULTIPLAN_GOAL_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(theme::MULTIPLAN_GOAL_FIELD_WIDTH_PX)).child(text_input(
            MULTIPLAN_GOAL_ID,
            tab.goal(),
            copy::MULTIPLAN_GOAL_PLACEHOLDER,
            move |text, window, cx| on_edit(text, window, cx),
        )))
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_GOAL_APPLY_ID,
            copy::MULTIPLAN_GOAL_ACTION,
            !tab.busy() && tab.goal_changed(),
            move |event, window, cx| on_apply(event, window, cx),
        ))
}

fn overview_page(
    view: &MultiplanAnalysisView,
    tab: &MultiplanTab,
    search: &Entity<InputState>,
    on_pick: &dyn Fn(&str) -> ClickHandler,
    on_refresh: ClickHandler,
    edits: HeaderEdits<'_>,
    side: Option<Div>,
) -> Div {
    let open = side.is_some();
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(header(view, tab, tab.approval(), on_refresh, edits))
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(work_queue(tab, search, on_pick))
                .children(side)
                .children((!open).then(|| do_next(view, on_pick))),
        )
}

fn neighbour_button(
    id: &'static str,
    label: &'static str,
    target: Option<String>,
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> impl IntoElement {
    let enabled = target.is_some();
    let handler: ClickHandler = match target {
        Some(id) => on_pick(&id),
        None => Box::new(|_, _, _| {}),
    };
    button(ButtonKind::Secondary, id, label, enabled, move |event, window, cx| {
        handler(event, window, cx)
    })
}

struct SidePanelHandlers<'a> {
    on_pick: &'a dyn Fn(&str) -> ClickHandler,
    on_close: ClickHandler,
    approval: ApprovalHandlers,
    panel: PanelHandlers<'a>,
}

fn pr_panel(
    tab: &MultiplanTab,
    view: &MultiplanApprovalView,
    handlers: SidePanelHandlers<'_>,
) -> Div {
    let SidePanelHandlers { on_pick, on_close, approval: approval_handlers, panel } = handlers;
    let (previous, next) = tab.neighbours();
    surface(SurfaceVariant::Standard)
        .p_3()
        .gap_3()
        .w(px(theme::MULTIPLAN_NEXT_WIDTH_PX))
        .flex_none()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(neighbour_button(
                    MULTIPLAN_PREVIOUS_ID,
                    copy::MULTIPLAN_PANEL_PREVIOUS,
                    previous,
                    on_pick,
                ))
                .child(neighbour_button(
                    MULTIPLAN_NEXT_ID,
                    copy::MULTIPLAN_PANEL_NEXT,
                    next,
                    on_pick,
                ))
                .child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_CLOSE_ID,
                    copy::MULTIPLAN_PANEL_CLOSE,
                    true,
                    move |event, window, cx| on_close(event, window, cx),
                )),
        )
        .children(tab.panel().map(|panel_view| multiplan_panel(&panel_view, panel)))
        .child(approval(view, approval_handlers))
}

fn graph_node(
    node: &MultiplanGraphNodeView,
    focused: bool,
    rect: &Rect,
    scale: f32,
) -> impl IntoElement {
    surface(SurfaceVariant::Standard)
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .h(px(rect.height))
        .p(px(theme::CANVAS_CARD_PADDING_PX * scale))
        .rounded(px(theme::CANVAS_CARD_RADIUS_PX * scale))
        .overflow_hidden()
        .cursor_pointer()
        .id(multiplan_node_id(&node.row.id))
        .when(focused, |card| card.shadow(vec![theme::focus_ring_shadow()]))
        .child(multiplan_row(&node.row, scale))
        .children(
            node.on_path
                .then(|| badge_scaled(copy::MULTIPLAN_ON_CRITICAL_PATH, BadgeTone::Warning, scale)),
        )
        .children((!node.depends_on.is_empty()).then(|| {
            div()
                .w_full()
                .truncate()
                .text_size(px(theme::TYPE_META_PX * scale))
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(copy::multiplan_depends_on(&node.depends_on.join(", "))))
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
    side: Option<Div>,
) -> Div {
    let scene = view.scene();
    let nodes: Vec<&MultiplanGraphNodeView> = view.nodes().collect();
    let cards = visible_indices(&scene.nodes, canvas.viewport, CULL_MARGIN_PX)
        .into_iter()
        .filter_map(|slot| {
            let node = nodes.get(slot)?;
            let rect = canvas.viewport.screen_rect(scene.nodes.get(slot)?);
            Some(
                graph_node(node, focus == Some(node.row.id.as_str()), &rect, canvas.viewport.scale)
                    .into_any_element(),
            )
        })
        .collect();
    let body =
        canvas_layers(canvas.viewport, scene, None, cards, canvas.bounds, canvas.on_canvas, false);
    div()
        .debug_selector(|| MULTIPLAN_GRAPH_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .children((!view.linked).then(|| muted_text(copy::MULTIPLAN_GRAPH_EMPTY)))
        .children(view.path_line.clone().map(|line| badge(line, BadgeTone::Warning)))
        .children(view.cycle_line.clone().map(|line| badge(line, BadgeTone::Danger)))
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(theme::MULTIPLAN_GRAPH_HEIGHT_PX))
                        .overflow_hidden()
                        .rounded(px(theme::CANVAS_CARD_RADIUS_PX))
                        .border_1()
                        .border_color(rgb(theme::palette().border))
                        .child(canvas_frame(canvas.focus, canvas.bounds, body, canvas.on_canvas)),
                )
                .children(side),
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
        let handler = on_section(section);
        button(
            ButtonKind::Secondary,
            id,
            label,
            tab.section != section,
            move |event, window, cx| handler(event, window, cx),
        )
    }))
}

fn summary(view: &MultiplanSummaryView) -> Div {
    div()
        .debug_selector(|| MULTIPLAN_SUMMARY_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(view.pill.label.clone(), view.pill.tone)),
        )
        .child(muted_text(format!("{} {}", copy::MULTIPLAN_REVISION, view.revision)))
        .child(muted_text(format!("{} {}", copy::MULTIPLAN_CONTENT_HASH, view.content_hash)))
        .child(meta_text(copy::MULTIPLAN_DECISION_SUMMARY))
        .children(view.decisions.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_DECISIONS)))
        .children(view.decisions.iter().map(|decision| {
            let answer = match &decision.answer {
                Some(label) => label.as_str(),
                None => copy::MULTIPLAN_UNANSWERED,
            };
            div()
                .flex()
                .flex_col()
                .child(muted_text(decision.prompt.clone()))
                .child(meta_text(answer.to_owned()))
                .children(decision.note.clone().map(muted_text))
        }))
        .child(meta_text(copy::MULTIPLAN_STEPS))
        .children(view.steps.iter().cloned().map(muted_text))
        .child(meta_text(copy::MULTIPLAN_VERIFICATION))
        .children(view.checks.iter().cloned().map(muted_text))
}

fn approval(view: &MultiplanApprovalView, handlers: ApprovalHandlers) -> Div {
    let ApprovalHandlers { on_confirm, on_approve, on_start } = handlers;
    div()
        .debug_selector(|| MULTIPLAN_APPROVAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .children(view.summary.as_ref().map(summary))
        .children(view.show_confirm.then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(toggle(
                    MULTIPLAN_CONFIRM_ID,
                    view.confirmed,
                    view.can_confirm,
                    move |event, window, cx| on_confirm(event, window, cx),
                ))
                .child(muted_text(copy::MULTIPLAN_APPROVAL_CONFIRM))
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_APPROVE_ID,
                    copy::MULTIPLAN_APPROVE_ACTION,
                    view.can_approve,
                    move |event, window, cx| on_approve(event, window, cx),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_START_ID,
                    copy::MULTIPLAN_START_ACTION,
                    view.can_start,
                    move |event, window, cx| on_start(event, window, cx),
                )),
        )
        .children(view.reason.clone().map(|reason| {
            div().debug_selector(|| MULTIPLAN_HINT_SELECTOR.to_owned()).child(muted_text(reason))
        }))
}

fn create_form(
    tab: &MultiplanTab,
    on_title: TextEditHandler,
    on_enter: &ActionHandler<()>,
    on_create: ClickHandler,
    on_stack: ClickHandler,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div().w(px(theme::MULTIPLAN_NAME_FIELD_WIDTH_PX)).child(
                text_input(
                    MULTIPLAN_TITLE_ID,
                    tab.title(),
                    copy::MULTIPLAN_NAME_PLACEHOLDER,
                    move |text, window, cx| on_title(text, window, cx),
                )
                .on_enter_action(on_enter, ()),
            ),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_CREATE_ID,
            copy::MULTIPLAN_CREATE_ACTION,
            !tab.title().trim().is_empty() && !tab.busy(),
            move |event, window, cx| on_create(event, window, cx),
        ))
        .child(stack_button(MULTIPLAN_STACK_EMPTY_ID, on_stack))
}

fn stack_button(id: &'static str, on_click: ClickHandler) -> impl IntoElement {
    button(ButtonKind::Primary, id, copy::MULTIPLAN_STACK_ACTION, true, move |event, window, cx| {
        on_click(event, window, cx)
    })
}

fn window_field(
    tab: &MultiplanTab,
    field: WindowField,
    on_edit: &dyn Fn(WindowField) -> TextEditHandler,
) -> Div {
    let (id, placeholder) = match field {
        WindowField::Start => (MULTIPLAN_WINDOW_START_ID, copy::MULTIPLAN_WINDOW_START_PLACEHOLDER),
        WindowField::End => (MULTIPLAN_WINDOW_END_ID, copy::MULTIPLAN_WINDOW_END_PLACEHOLDER),
        WindowField::Zone => (MULTIPLAN_WINDOW_ZONE_ID, copy::MULTIPLAN_WINDOW_ZONE_PLACEHOLDER),
        WindowField::Days => (MULTIPLAN_WINDOW_DAYS_ID, copy::MULTIPLAN_WINDOW_DAYS_PLACEHOLDER),
    };
    let handler = on_edit(field);
    div().w(px(theme::MULTIPLAN_WINDOW_FIELD_WIDTH_PX)).child(text_input(
        id,
        tab.window_field(field),
        placeholder,
        move |text, window, cx| handler(text, window, cx),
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
            let handler = on_repository(path);
            button(
                ButtonKind::Secondary,
                multiplan_stack_repository_id(path),
                path.clone(),
                true,
                move |event, window, cx| handler(event, window, cx),
            )
        }))
        .children(
            choices
                .is_some_and(|stacks| stacks.is_empty())
                .then(|| muted_text(copy::MULTIPLAN_STACK_NO_STACKS)),
        )
        .children(choices.into_iter().flatten().map(|stack| {
            let handler = on_pick(stack.id.as_str());
            button(
                ButtonKind::Primary,
                multiplan_stack_choice_id(stack.id.as_str()),
                stack_label(stack),
                !tab.busy(),
                move |event, window, cx| handler(event, window, cx),
            )
        }))
        .child(button(
            ButtonKind::Ghost,
            MULTIPLAN_STACK_CANCEL_ID,
            copy::MULTIPLAN_STACK_CANCEL,
            true,
            move |event, window, cx| on_cancel(event, window, cx),
        ))
}

fn window_line(tab: &MultiplanTab, edit: WindowEdit<'_>) -> Div {
    let WindowEdit { on_edit, on_enabled, on_apply } = edit;
    let line = match tab.window() {
        Some(window) => copy::multiplan_window(&window.local_start, &window.zone, window.enabled),
        None => copy::MULTIPLAN_NO_WINDOW.to_owned(),
    };
    div()
        .debug_selector(|| MULTIPLAN_WINDOW_SELECTOR.to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(muted_text(line))
        .children(
            [WindowField::Start, WindowField::End, WindowField::Zone, WindowField::Days]
                .map(|field| window_field(tab, field, on_edit)),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(toggle(
                    MULTIPLAN_WINDOW_ENABLED_ID,
                    tab.window_enabled(),
                    !tab.busy(),
                    move |event, window, cx| on_enabled(event, window, cx),
                ))
                .child(muted_text(copy::MULTIPLAN_WINDOW_ENABLED)),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_WINDOW_APPLY_ID,
            copy::MULTIPLAN_WINDOW_ACTION,
            !tab.busy() && tab.window_ready(),
            move |event, window, cx| on_apply(event, window, cx),
        ))
}

fn nearby_row(
    view: &MultiplanNearbyView,
    enabled: bool,
    on_add: &dyn Fn(&str) -> ClickHandler,
) -> Div {
    let handler = on_add(&view.id);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(meta_text(view.key.clone()))
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(view.title.clone())))
        .child(meta_text(view.repository.clone()))
        .child(button(
            ButtonKind::Secondary,
            multiplan_add_id(&view.id),
            copy::MULTIPLAN_ADD_ACTION,
            enabled,
            move |event, window, cx| handler(event, window, cx),
        ))
}

fn nearby(
    tab: &MultiplanTab,
    on_add: &dyn Fn(&str) -> ClickHandler,
    on_toggle: ClickHandler,
) -> Div {
    let rows = tab.nearby();
    let open = tab.nearby_open();
    let label = if open { copy::MULTIPLAN_NEARBY_HIDE } else { copy::MULTIPLAN_NEARBY_SHOW };
    multiplan_section(copy::MULTIPLAN_NEARBY, rows.len().to_string())
        .debug_selector(|| MULTIPLAN_NEARBY_SELECTOR.to_owned())
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_NEARBY_TOGGLE_ID,
            label,
            true,
            move |event, window, cx| on_toggle(event, window, cx),
        ))
        .children(
            (open && tab.nearby_loaded() && rows.is_empty())
                .then(|| muted_text(copy::MULTIPLAN_NEARBY_EMPTY)),
        )
        .children(
            open.then(|| rows.iter().map(|row| nearby_row(row, !tab.busy(), on_add)))
                .into_iter()
                .flatten(),
        )
}

pub fn multiplan(tab: &MultiplanTab, handlers: MultiplanHandlers<'_>) -> Div {
    let on_title = handlers.on_title;
    let on_title_enter = handlers.on_title_enter;
    let on_create = handlers.on_create;
    let overview = tab.section == MultiplanSection::Overview;
    let side = tab.approval().filter(|approval| approval.summary.is_some()).map(|approval_view| {
        pr_panel(
            tab,
            approval_view,
            SidePanelHandlers {
                on_pick: handlers.on_pick,
                on_close: handlers.on_close,
                approval: ApprovalHandlers {
                    on_confirm: handlers.on_confirm,
                    on_approve: handlers.on_approve,
                    on_start: handlers.on_start,
                },
                panel: PanelHandlers {
                    on_action: handlers.on_action,
                    on_note: handlers.on_note,
                    on_mark_read: handlers.on_mark_read,
                },
            },
        )
    });
    let (overview_side, graph_side) = if overview { (side, None) } else { (None, side) };
    let body = match tab.load {
        MultiplanLoad::Idle | MultiplanLoad::Failed => div(),
        MultiplanLoad::Loading => div().child(muted_text(copy::MULTIPLAN_LOADING)),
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
                ))
                .child(guide())
            }))
            .child(div().flex().flex_wrap().items_center().gap_2().children(
                Some(tab.choices()).filter(|choices| choices.len() > 1).into_iter().flatten().map(
                    |choice| {
                        let handler = (handlers.on_select)(&choice.id);
                        button(
                            ButtonKind::Secondary,
                            multiplan_switch_id(&choice.id),
                            choice.title,
                            !choice.active,
                            move |event, window, cx| handler(event, window, cx),
                        )
                    },
                ),
            ))
            .children(
                (!tab.is_empty())
                    .then(|| stack_button(MULTIPLAN_STACK_ID, (handlers.on_stack_open)())),
            )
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
                    graph_side,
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
                            on_edit: handlers.on_goal_edit,
                            on_apply: handlers.on_goal_apply,
                        },
                        window: WindowEdit {
                            on_edit: handlers.on_window_edit,
                            on_enabled: handlers.on_window_enabled,
                            on_apply: handlers.on_window_apply,
                        },
                    },
                    overview_side,
                )
            }))
            .children(
                tab.analysis()
                    .filter(|_| overview)
                    .map(|_| nearby(tab, handlers.on_add, handlers.on_nearby_toggle)),
            ),
    };
    div()
        .debug_selector(|| MULTIPLAN_VIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(body)
}
