use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, TextEditHandler, badge, button, meta_text, muted_text,
    section_title, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_APPROVAL_SELECTOR, MULTIPLAN_APPROVE_ID, MULTIPLAN_BOARD_SELECTOR,
    MULTIPLAN_CONFIRM_ID, MULTIPLAN_CREATE_ID, MULTIPLAN_EMPTY_SELECTOR, MULTIPLAN_GRAPH_SELECTOR,
    MULTIPLAN_GUIDE_ID, MULTIPLAN_GUIDE_SELECTOR, MULTIPLAN_HINT_SELECTOR,
    MULTIPLAN_NEARBY_SELECTOR, MULTIPLAN_NEXT_SELECTOR, MULTIPLAN_REFRESH_ID,
    MULTIPLAN_SECTION_DEPENDENCIES_ID, MULTIPLAN_SECTION_OVERVIEW_ID, MULTIPLAN_START_ID,
    MULTIPLAN_SUMMARY_SELECTOR, MULTIPLAN_TITLE_ID, MULTIPLAN_TOTALS_SELECTOR,
    MULTIPLAN_VIEW_SELECTOR, MULTIPLAN_WINDOW_SELECTOR, multiplan_add_id, multiplan_pr_id,
    multiplan_switch_id,
};
use crate::model::{
    MultiplanAnalysisView, MultiplanApprovalView, MultiplanGraphNodeView, MultiplanGraphView,
    MultiplanLoad, MultiplanNearbyView, MultiplanSection, MultiplanSummaryView, MultiplanTab,
    QuestionAction,
};
use crate::molecules::{empty_state, multiplan_row};
use crate::organisms::multiplan_panel::{PanelHandlers, multiplan_panel};

pub struct MultiplanHandlers<'a> {
    pub on_select: &'a dyn Fn(&str) -> ClickHandler,
    pub on_guide: ClickHandler,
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
}

struct ApprovalHandlers<'a> {
    on_pick: &'a dyn Fn(&str) -> ClickHandler,
    on_confirm: ClickHandler,
    on_approve: ClickHandler,
    on_start: ClickHandler,
    on_refresh: ClickHandler,
}

fn guide() -> Div {
    div()
        .debug_selector(|| MULTIPLAN_GUIDE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::MULTIPLAN_GUIDE_TITLE))
        .children(
            copy::MULTIPLAN_GUIDE_STEPS
                .iter()
                .map(|(title, detail)| div().child(meta_text(*title)).child(muted_text(*detail))),
        )
}

fn analysis(view: &MultiplanAnalysisView) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .debug_selector(|| MULTIPLAN_TOTALS_SELECTOR.to_owned())
                .child(muted_text(view.totals.clone())),
        )
        .child(
            div()
                .debug_selector(|| MULTIPLAN_BOARD_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::MULTIPLAN_BOARD))
                .children(view.board.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_PRS)))
                .children(view.board.iter().map(|group| {
                    div()
                        .flex()
                        .flex_col()
                        .child(meta_text(group.title.clone()))
                        .children(group.rows.iter().map(multiplan_row))
                })),
        )
        .child(
            div()
                .debug_selector(|| MULTIPLAN_NEXT_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::MULTIPLAN_NEXT))
                .children(view.next.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_RANKED)))
                .children(view.next.iter().map(|next| {
                    div()
                        .flex()
                        .flex_col()
                        .child(meta_text(copy::multiplan_rank(next.rank, next.bucket)))
                        .child(multiplan_row(&next.row))
                        .child(muted_text(next.reasons.join(" · ")))
                })),
        )
}

fn graph_node(node: &MultiplanGraphNodeView) -> Div {
    div()
        .flex()
        .flex_col()
        .child(multiplan_row(&node.row))
        .children(node.on_path.then(|| meta_text(copy::MULTIPLAN_ON_CRITICAL_PATH)))
        .children(
            (!node.depends_on.is_empty())
                .then(|| muted_text(copy::multiplan_depends_on(&node.depends_on.join(", ")))),
        )
}

fn dependencies(view: &MultiplanGraphView) -> Div {
    div()
        .debug_selector(|| MULTIPLAN_GRAPH_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .children((!view.linked).then(|| muted_text(copy::MULTIPLAN_GRAPH_EMPTY)))
        .children(view.path_line.clone().map(muted_text))
        .children(view.cycle_line.clone().map(muted_text))
        .children(view.nodes.iter().map(graph_node))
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
                .child(meta_text(view.heading.clone()))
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

fn approval(view: &MultiplanApprovalView, handlers: ApprovalHandlers<'_>) -> Div {
    let ApprovalHandlers { on_pick, on_confirm, on_approve, on_start, on_refresh } = handlers;
    div()
        .debug_selector(|| MULTIPLAN_APPROVAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::MULTIPLAN_APPROVAL_TITLE))
        .child(muted_text(view.counts.clone()))
        .child(muted_text(copy::MULTIPLAN_APPROVAL_SELECT_PR))
        .child(div().flex().flex_wrap().gap_2().children(view.choices.iter().map(|choice| {
            let handler = on_pick(&choice.id);
            button(
                ButtonKind::Secondary,
                multiplan_pr_id(&choice.id),
                choice.title.clone(),
                !choice.active,
                move |event, window, cx| handler(event, window, cx),
            )
        })))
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
                ))
                .child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_REFRESH_ID,
                    copy::MULTIPLAN_REFRESH_ACTION,
                    view.can_refresh,
                    move |event, window, cx| on_refresh(event, window, cx),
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
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div().flex_1().min_w_0().child(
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
            !tab.title().trim().is_empty(),
            move |event, window, cx| on_create(event, window, cx),
        ))
}

fn window_line(tab: &MultiplanTab) -> Div {
    let line = match tab.window() {
        Some(window) => copy::multiplan_window(&window.local_start, &window.zone, window.enabled),
        None => copy::MULTIPLAN_NO_WINDOW.to_owned(),
    };
    div().debug_selector(|| MULTIPLAN_WINDOW_SELECTOR.to_owned()).child(muted_text(line))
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

fn nearby(tab: &MultiplanTab, on_add: &dyn Fn(&str) -> ClickHandler) -> Div {
    let rows = tab.nearby();
    div()
        .debug_selector(|| MULTIPLAN_NEARBY_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::MULTIPLAN_NEARBY))
        .children(
            (tab.nearby_loaded() && rows.is_empty())
                .then(|| muted_text(copy::MULTIPLAN_NEARBY_EMPTY)),
        )
        .children(rows.iter().map(|row| nearby_row(row, !tab.busy(), on_add)))
}

pub fn multiplan(tab: &MultiplanTab, handlers: MultiplanHandlers<'_>) -> Div {
    let on_guide = handlers.on_guide;
    let on_title = handlers.on_title;
    let on_title_enter = handlers.on_title_enter;
    let on_create = handlers.on_create;
    let overview = tab.section == MultiplanSection::Overview;
    let body = match tab.load {
        MultiplanLoad::Idle | MultiplanLoad::Failed => div(),
        MultiplanLoad::Loading => div().child(muted_text(copy::MULTIPLAN_LOADING)),
        MultiplanLoad::Loaded => div()
            .flex()
            .flex_col()
            .gap_3()
            .children(
                tab.is_empty()
                    .then(|| empty_state(copy::MULTIPLAN_EMPTY, None, MULTIPLAN_EMPTY_SELECTOR)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(tab.choices().into_iter().map(|choice| {
                        let handler = (handlers.on_select)(&choice.id);
                        button(
                            ButtonKind::Secondary,
                            multiplan_switch_id(&choice.id),
                            choice.title,
                            !choice.active,
                            move |event, window, cx| handler(event, window, cx),
                        )
                    }))
                    .child(button(
                        ButtonKind::Secondary,
                        MULTIPLAN_GUIDE_ID,
                        if tab.guide_visible {
                            copy::MULTIPLAN_GUIDE_HIDE
                        } else {
                            copy::MULTIPLAN_GUIDE_SHOW
                        },
                        true,
                        move |event, window, cx| on_guide(event, window, cx),
                    )),
            )
            .children(
                tab.is_empty().then(|| create_form(tab, on_title, &on_title_enter, on_create)),
            )
            .children(tab.guide_visible.then(guide))
            .children(tab.analysis().map(|_| section_tabs(tab, handlers.on_section)))
            .children(tab.analysis().filter(|_| !overview).map(|view| dependencies(&view.graph)))
            .children(tab.analysis().filter(|_| overview).map(analysis))
            .children(tab.analysis().filter(|_| overview).map(|_| window_line(tab)))
            .children(tab.analysis().filter(|_| overview).map(|_| nearby(tab, handlers.on_add)))
            .children(tab.approval().filter(|_| overview).map(|view| {
                approval(
                    view,
                    ApprovalHandlers {
                        on_pick: handlers.on_pick,
                        on_confirm: handlers.on_confirm,
                        on_approve: handlers.on_approve,
                        on_start: handlers.on_start,
                        on_refresh: handlers.on_refresh,
                    },
                )
            }))
            .children(tab.panel().filter(|_| overview).map(|view| {
                multiplan_panel(
                    &view,
                    PanelHandlers {
                        on_action: handlers.on_action,
                        on_note: handlers.on_note,
                        on_mark_read: handlers.on_mark_read,
                    },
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
