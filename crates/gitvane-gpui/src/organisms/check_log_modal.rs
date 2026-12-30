use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, FocusHandle, KeyDownEvent, Role, ScrollHandle, div, px, rgb};
use gpui_base::v_flex;
use gpui_component::input::InputState;
use shared_types::ci_runs::CiRunState;

use crate::atoms::{
    BadgeTone, ButtonKind, IconButtonKind, IconName, ScrollRegion, TooltipExt, action_click,
    button, control, flow_top, flow_width_px, icon_button, mono_text, press, press_if,
    secondary_button, section_title, status_dot,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_CHECK_LOG_BROWSER_ID, REVIEW_CHECK_LOG_CLOSE_ID, REVIEW_CHECK_LOG_COPY_ID,
    REVIEW_CHECK_LOG_EMPTY_SELECTOR, REVIEW_CHECK_LOG_FOLD_ID, REVIEW_CHECK_LOG_LIST_ID,
    REVIEW_CHECK_LOG_MODAL_SELECTOR, REVIEW_CHECK_LOG_NEXT_ERROR_ID, REVIEW_CHECK_LOG_OUTLINE_ID,
    REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID, REVIEW_CHECK_LOG_RERUN_ID, REVIEW_CHECK_LOG_TIMESTAMPS_ID,
    REVIEW_CHECK_LOG_WRAP_ID, REVIEW_CHECK_RERUN_CONFIRMATION, review_check_log_entry_id,
};
use crate::model::{
    CheckLog, CheckLogPhase, LogFold, LogOutlineEntry, LogSubject, ReviewCheckState,
    group_thousands,
};
use crate::organisms::ci_runs::duration_text;
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::organisms::review_side_pane::{RerunUi, check_badge};
use crate::organisms::{
    FoldHandler, ModalSections, ModalShell, ci_state_tone, discard_confirmation, log_find,
    log_line_count, log_toggle, log_view, modal_bar, modal_empty, modal_footer, modal_shell,
    scrim_modal,
};
use crate::theme;

pub struct CheckLogModal<'a> {
    pub subject: &'a LogSubject,
    pub log: Option<&'a CheckLog>,
    pub rerun: RerunUi<'a>,
    pub focus: &'a FocusHandle,
    pub find: &'a Entity<InputState>,
    pub scroll: &'a ScrollHandle,
}

pub fn check_log_modal(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> AnyElement {
    let close = Rc::clone(on_action);
    let query_empty = props.log.is_none_or(|log| log.find().query().is_empty());
    let confirming =
        props.subject.job_id.as_deref().is_some_and(|id| props.rerun.confirming == Some(id));
    modal_shell(
        &ModalShell {
            selector: REVIEW_CHECK_LOG_MODAL_SELECTOR,
            width_px: theme::CHECK_LOG_MODAL_WIDTH_PX,
            height_px: theme::CHECK_LOG_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: header(props, on_action),
            toolbar: match props.log {
                Some(log) => toolbar(props, log, on_action),
                None => div(),
            },
            body: v_flex()
                .flex_1()
                .min_h_0()
                .children(props.subject.excerpt.clone().map(|excerpt| {
                    div().debug_selector(|| excerpt.to_string()).p_3().child(excerpt)
                }))
                .child(match props.log {
                    Some(log) => body(props, log, on_action),
                    None => notice(copy::REVIEW_CHECK_NO_LOG),
                }),
            footer: match props.log {
                Some(log) => footer(log),
                None => div(),
            },
        },
        move |_: &KeyDownEvent, _, cx| {
            close(
                if confirming {
                    ReviewAction::CancelRerunCheckJob
                } else if query_empty {
                    ReviewAction::CloseCheckLog
                } else {
                    ReviewAction::CloseCheckLogFind
                },
                cx,
            )
        },
    )
}

fn state_color(state: ReviewCheckState) -> u32 {
    let palette = theme::palette();
    match state {
        ReviewCheckState::Failed => palette.danger,
        ReviewCheckState::Cancelled => BadgeTone::Warning.color(),
        ReviewCheckState::Running => palette.blue,
        ReviewCheckState::Passed => palette.success,
        ReviewCheckState::Skipped => palette.text_muted,
    }
}

fn header(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let check = props.subject;
    let facts = copy::review_check_log_facts(
        check.attempt,
        check.duration.as_deref(),
        props.log.and_then(CheckLog::runner).map(|runner| &**runner),
    );
    let unsuccessful =
        matches!(check.state, ReviewCheckState::Failed | ReviewCheckState::Cancelled);
    let rerunnable = (unsuccessful || check.state == ReviewCheckState::Running) && check.rerunnable;
    let rerun_ready = unsuccessful && !props.rerun.in_flight;
    let confirming = check.job_id.as_deref().is_some_and(|id| props.rerun.confirming == Some(id));
    let bar = modal_bar()
        .child(div().flex_none().child(status_dot(state_color(check.state))))
        .child(
            section_title(check.name.clone())
                .debug_selector(|| check.name.to_string())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(div().flex_none().child(check_badge(check.state)))
        .children(check.workflow.clone().map(crate::atoms::meta_text))
        .children((!facts.is_empty()).then(|| mono_text(facts, palette.text_muted).flex_none()))
        .children(check.job_id.as_ref().filter(|_| rerunnable).map(|job_id| {
            div().flex_none().child(button(
                ButtonKind::Secondary,
                REVIEW_CHECK_LOG_RERUN_ID,
                copy::REVIEW_CHECK_RERUN,
                press_if(
                    rerun_ready,
                    action_click(on_action, ReviewAction::RerunCheckJob(job_id.clone())),
                ),
            ))
        }))
        .children(props.log.map(|_| {
            div().flex_none().child(button(
                ButtonKind::Secondary,
                REVIEW_CHECK_LOG_COPY_ID,
                copy::REVIEW_CHECK_LOG_COPY,
                press(action_click(on_action, ReviewAction::CopyCheckLog)),
            ))
        }))
        .child(div().flex_none().child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_BROWSER_ID,
            copy::REPO_PR_OPEN_BROWSER,
            press_if(
                check.url.is_some(),
                action_click(on_action, ReviewAction::OpenCheckUrl(check.url.clone())),
            ),
        )))
        .child(div().flex_none().child(icon_button(
            REVIEW_CHECK_LOG_CLOSE_ID,
            IconName::X,
            copy::REVIEW_CHECK_LOG_CLOSE,
            IconButtonKind::Chrome,
            press(action_click(on_action, ReviewAction::CloseCheckLog)),
        )));
    let confirmation = confirming.then(|| {
        scrim_modal(discard_confirmation(
            REVIEW_CHECK_RERUN_CONFIRMATION,
            copy::REVIEW_CHECK_RERUN_TITLE,
            &check.name,
            copy::REVIEW_CHECK_RERUN_WARNING,
            copy::REVIEW_CHECK_RERUN,
            Box::new(action_click(on_action, ReviewAction::ConfirmRerunCheckJob)),
            Box::new(action_click(on_action, ReviewAction::CancelRerunCheckJob)),
        ))
    });
    v_flex().child(bar).children(confirmation)
}

fn error_navigator(log: &CheckLog, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let stepping = log.error_count() > 0;
    let counter = copy::review_check_log_errors(log.error_rank(), log.error_count());
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .rounded(px(theme::RADIUS_MD_PX))
        .bg(if stepping { palette.danger_soft.rgba() } else { rgb(palette.surface_sunken) })
        .child(mono_text(counter, if stepping { palette.danger } else { palette.text_muted }))
        .child(icon_button(
            REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID,
            IconName::ChevronUp,
            copy::REVIEW_CHECK_LOG_PREVIOUS_ERROR,
            IconButtonKind::Compact,
            press_if(stepping, action_click(on_action, ReviewAction::PreviousCheckLogError)),
        ))
        .child(icon_button(
            REVIEW_CHECK_LOG_NEXT_ERROR_ID,
            IconName::ChevronDown,
            copy::REVIEW_CHECK_LOG_NEXT_ERROR,
            IconButtonKind::Compact,
            press_if(stepping, action_click(on_action, ReviewAction::NextCheckLogError)),
        ))
}

fn toolbar(props: &CheckLogModal<'_>, log: &CheckLog, on_action: &ReviewHandler) -> Div {
    let fold_label =
        if log.all_collapsed() { copy::REVIEW_EXPAND_ALL } else { copy::REVIEW_COLLAPSE_ALL };
    modal_bar()
        .child(error_navigator(log, on_action))
        .child(log_find(props.find, log))
        .child(div().flex_1())
        .child(log_toggle(
            REVIEW_CHECK_LOG_TIMESTAMPS_ID,
            copy::REVIEW_CHECK_LOG_TIMESTAMPS,
            log.timestamps(),
            action_click(on_action, ReviewAction::ToggleCheckLogTimestamps),
        ))
        .child(log_toggle(
            REVIEW_CHECK_LOG_WRAP_ID,
            copy::REVIEW_CHECK_LOG_WRAP,
            log.flow().wrap(),
            action_click(on_action, ReviewAction::ToggleCheckLogWrap),
        ))
        .child(secondary_button(
            REVIEW_CHECK_LOG_FOLD_ID,
            fold_label,
            action_click(on_action, ReviewAction::CollapseCheckLogGroups(!log.all_collapsed())),
        ))
}

fn body(props: &CheckLogModal<'_>, log: &CheckLog, on_action: &ReviewHandler) -> Div {
    match log.phase() {
        CheckLogPhase::Loading => v_flex()
            .flex_1()
            .min_h_0()
            .child(super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES)),
        CheckLogPhase::Failed => v_flex().flex_1().min_h_0(),
        CheckLogPhase::Pending => notice(copy::REVIEW_CHECK_LOG_PENDING),
        CheckLogPhase::Ready if log.line_count() == 0 => notice(copy::REVIEW_CHECK_LOG_EMPTY),
        CheckLogPhase::Ready => div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(outline(props, log, on_action))
            .child(log_view(REVIEW_CHECK_LOG_LIST_ID, log, props.scroll, &folds(on_action))),
    }
}

fn folds(on_action: &ReviewHandler) -> FoldHandler {
    let on_action = Rc::clone(on_action);
    Rc::new(move |fold, cx| {
        let action = match fold {
            LogFold::Step(step) => ReviewAction::ToggleCheckLogStep(step),
            LogFold::Group(group) => ReviewAction::ToggleCheckLogGroup(group),
        };
        on_action(action, cx)
    })
}

fn entry_color(entry: &LogOutlineEntry) -> u32 {
    let palette = theme::palette();
    match entry.state {
        Some(state) => ci_state_tone(state).color(),
        None if entry.errors > 0 => palette.danger,
        None => palette.success,
    }
}

fn outline(props: &CheckLogModal<'_>, log: &CheckLog, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let heights = log.row_heights(flow_width_px(props.scroll));
    let top_px = heights.offset_of(flow_top(props.scroll, &heights));
    let marked = log.entry_at(&heights, top_px, f32::from(props.scroll.bounds().size.height));
    let rows = log.outline().into_iter().enumerate().map(|(index, entry)| {
        let failed = entry.errors > 0 || entry.state == Some(CiRunState::Failure);
        let stat = match entry.state {
            Some(_) => duration_text(entry.seconds),
            None => (entry.errors == 0).then(|| group_thousands(entry.lines as u64)),
        };
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .when(marked == Some(index), |row| row.bg(palette.accent_bg.rgba()))
            .text_color(rgb(if failed { palette.danger } else { palette.text }))
            .child(div().flex_none().child(status_dot(entry_color(&entry))))
            .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
            .children((entry.errors > 0).then(|| {
                div().flex_none().child(copy::review_check_log_entry_errors(entry.errors))
            }))
            .children(
                stat.map(|stat| div().flex_none().text_color(rgb(palette.text_faint)).child(stat)),
            );
        let id = review_check_log_entry_id(index);
        let select = press(action_click(on_action, ReviewAction::SelectCheckLogEntry(index)));
        control(row, id.clone(), Role::Button, entry.name.clone(), select)
            .debug_selector(move || id.to_string())
            .hint(entry.name)
    });
    let list = v_flex().children(rows).h_full().scroll_y(REVIEW_CHECK_LOG_OUTLINE_ID);
    div()
        .flex_none()
        .w(px(theme::CHECK_LOG_OUTLINE_WIDTH_PX))
        .h_full()
        .border_r_1()
        .border_color(rgb(palette.border))
        .debug_selector(|| REVIEW_CHECK_LOG_OUTLINE_ID.to_owned())
        .child(list)
}

fn notice(line: &'static str) -> Div {
    modal_empty(line, REVIEW_CHECK_LOG_EMPTY_SELECTOR).debug_selector(|| line.to_owned())
}

fn footer(log: &CheckLog) -> Div {
    modal_footer()
        .child(log_line_count(log, log.truncated()))
        .children(log.fetched_label().map(|label| copy::review_check_log_fetched(&label)))
        .children(log.truncated().then_some(copy::REVIEW_CHECK_LOG_TRUNCATED))
        .child(div().flex_1())
        .child(copy::REVIEW_CHECK_LOG_HINTS)
}
