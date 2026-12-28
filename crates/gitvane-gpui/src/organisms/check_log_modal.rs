use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, Entity, FocusHandle, FontWeight, HighlightStyle, Hsla, KeyDownEvent, Role,
    ScrollHandle, SharedString, Stateful, StyledText, div, px, rgb, transparent_black,
};
use gpui_base::v_flex;
use gpui_component::input::InputState;
use shared_types::ci_runs::{CiRunState, span_seconds};

use crate::atoms::{
    BadgeTone, ButtonKind, HScroll, IconButtonKind, IconName, LineFlow, ScrollRegion, TooltipExt,
    action_click, button, control, counted_input_field, flow_list, flow_top, flow_width_px,
    flow_window, hscrollbar, icon_button, mono_text, press, press_if, pressable, secondary_button,
    section_title, status_dot, wrapped_styled,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_CHECK_LOG_BROWSER_ID, REVIEW_CHECK_LOG_CLOSE_ID, REVIEW_CHECK_LOG_COPY_ID,
    REVIEW_CHECK_LOG_EMPTY_SELECTOR, REVIEW_CHECK_LOG_FOLD_ID, REVIEW_CHECK_LOG_LIST_ID,
    REVIEW_CHECK_LOG_MODAL_SELECTOR, REVIEW_CHECK_LOG_NEXT_ERROR_ID, REVIEW_CHECK_LOG_OUTLINE_ID,
    REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID, REVIEW_CHECK_LOG_RERUN_ID, REVIEW_CHECK_LOG_TIMESTAMPS_ID,
    REVIEW_CHECK_LOG_WRAP_ID, REVIEW_CHECK_RERUN_CONFIRMATION, review_check_log_entry_id,
    review_check_log_group_id, review_check_log_step_id,
};
use crate::model::{
    CheckLog, CheckLogLine, CheckLogLineKind, CheckLogPhase, CheckLogRow, CheckLogSpan,
    CheckLogTone, GROUP_CLOSED_MARK, GROUP_OPEN_MARK, GROUP_SUFFIX_SEPARATOR, GroupHeader,
    LogOutlineEntry, LogSubject, ReviewCheckState, group_thousands,
};
use crate::organisms::ci_runs::duration_text;
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::organisms::review_side_pane::{RerunUi, check_badge};
use crate::organisms::{
    ModalSections, ModalShell, ci_state_tone, discard_confirmation, modal_bar, modal_empty,
    modal_footer, modal_shell, scrim_modal,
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

fn toggle(
    id: &'static str,
    label: &'static str,
    pressed: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let kind = if pressed { ButtonKind::Pressed } else { ButtonKind::Secondary };
    button(kind, id, label, press(on_click))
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

fn find_control(props: &CheckLogModal<'_>, log: &CheckLog) -> Div {
    let counter: SharedString =
        if log.query_pending() { SharedString::default() } else { log.find_counter().into() };
    counted_input_field(props.find, counter)
        .w(px(theme::CHECK_LOG_FIND_WIDTH_PX))
        .flex_shrink_1()
        .min_w_0()
}

fn toolbar(props: &CheckLogModal<'_>, log: &CheckLog, on_action: &ReviewHandler) -> Div {
    let fold_label =
        if log.all_collapsed() { copy::REVIEW_EXPAND_ALL } else { copy::REVIEW_COLLAPSE_ALL };
    modal_bar()
        .child(error_navigator(log, on_action))
        .child(find_control(props, log))
        .child(div().flex_1())
        .child(toggle(
            REVIEW_CHECK_LOG_TIMESTAMPS_ID,
            copy::REVIEW_CHECK_LOG_TIMESTAMPS,
            log.timestamps(),
            action_click(on_action, ReviewAction::ToggleCheckLogTimestamps),
        ))
        .child(toggle(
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
            .child(log_view(props, log, on_action)),
    }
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

fn step_row(log: &CheckLog, index: usize, on_action: &ReviewHandler) -> Option<AnyElement> {
    let palette = theme::palette();
    let step = log.steps().get(index)?;
    let mark = if log.step_collapsed(index) { GROUP_CLOSED_MARK } else { GROUP_OPEN_MARK };
    let failed = step.state == CiRunState::Failure;
    let name = SharedString::from(step.name.clone());
    let row =
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .w_full()
            .h_full()
            .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if failed { palette.danger } else { palette.text }))
            .child(div().flex_none().child(mark))
            .child(div().flex_none().child(status_dot(ci_state_tone(step.state).color())))
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .children(duration_text(span_seconds(step.started_at, step.finished_at)).map(
                |duration| div().flex_none().text_color(rgb(palette.text_faint)).child(duration),
            ));
    let label = format!("{name}, {}", copy::ci_state_label(step.state));
    let id = review_check_log_step_id(index);
    let toggle = press(action_click(on_action, ReviewAction::ToggleCheckLogStep(index)));
    let row = control(row, id.clone(), Role::Button, label, toggle);
    Some(row.debug_selector(move || id.to_string()).into_any_element())
}

fn notice(line: &'static str) -> Div {
    modal_empty(line, REVIEW_CHECK_LOG_EMPTY_SELECTOR).debug_selector(|| line.to_owned())
}

fn tone_color(tone: CheckLogTone) -> u32 {
    let palette = theme::palette();
    match tone {
        CheckLogTone::Red => palette.ansi_red,
        CheckLogTone::Green => palette.ansi_green,
        CheckLogTone::Yellow => palette.ansi_yellow,
        CheckLogTone::Blue => palette.ansi_blue,
        CheckLogTone::Magenta => palette.ansi_magenta,
        CheckLogTone::Cyan => palette.ansi_cyan,
        CheckLogTone::White => palette.ansi_white,
        CheckLogTone::Dim => palette.ansi_dim,
    }
}

fn span_style(span: &CheckLogSpan) -> HighlightStyle {
    HighlightStyle {
        color: span.tone.map(|tone| rgb(tone_color(tone)).into()),
        font_weight: span.bold.then_some(FontWeight::BOLD),
        ..HighlightStyle::default()
    }
}

fn styled_line(
    line: &CheckLogLine,
    header: Option<&GroupHeader>,
    columns: Option<usize>,
) -> StyledText {
    let mut text = String::new();
    text.extend(header.map(|header| header.mark));
    let mut marks: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for span in &line.spans {
        let start = text.len();
        text.push_str(&span.text);
        if span.tone.is_some() || span.bold {
            marks.push((start..text.len(), span_style(span)));
        }
    }
    if let Some(suffix) = header.and_then(|header| header.suffix.as_deref()) {
        let start = text.len();
        text.push_str(GROUP_SUFFIX_SEPARATOR);
        text.push_str(suffix);
        let muted = HighlightStyle {
            color: Some(rgb(theme::palette().text_faint).into()),
            ..HighlightStyle::default()
        };
        marks.push((start..text.len(), muted));
    }
    wrapped_styled(SharedString::from(text), marks, columns).0
}

fn gutter(width_px: f32, text: Option<SharedString>, color: u32) -> Div {
    div()
        .flex_none()
        .w(px(width_px))
        .pr_2()
        .whitespace_nowrap()
        .text_right()
        .text_color(rgb(color))
        .children(text)
}

fn group_rail() -> Div {
    div()
        .flex_none()
        .w(px(theme::CHECK_LOG_GROUP_INDENT_PX))
        .h_full()
        .border_l_1()
        .border_color(rgb(theme::palette().control_border))
}

fn log_row(
    log: &CheckLog,
    row: usize,
    line: &CheckLogLine,
    flow: LineFlow,
    on_action: &ReviewHandler,
) -> AnyElement {
    let palette = theme::palette();
    let current = log.current_error_row() == Some(row);
    let background = match line.kind {
        CheckLogLineKind::Error => Some(palette.danger_soft.rgba()),
        CheckLogLineKind::Warning => Some(palette.warning_soft.rgba()),
        _ if log.is_hit_row(row) => Some(palette.found_bg.rgba()),
        _ => None,
    };
    let rule: Hsla = match line.kind {
        CheckLogLineKind::Error => rgb(palette.danger).into(),
        CheckLogLineKind::Warning => rgb(palette.warning).into(),
        _ => transparent_black(),
    };
    let member = line.group.is_some() && line.kind != CheckLogLineKind::GroupStart;
    let header = log.group_header(line);
    let failing = header.as_ref().is_some_and(|header| header.failing);
    let text = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(
        div().flex_none().ml(px(-flow.x_px)).child(styled_line(
            line,
            header.as_ref(),
            flow.columns,
        )),
    );
    let frame = div()
        .flex()
        .items_start()
        .w_full()
        .h_full()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .line_height(px(theme::sized(theme::CHECK_LOG_ROW_PX)))
        .text_color(rgb(if failing { palette.danger } else { palette.text }))
        .when(current, |frame| frame.border_1())
        .border_l(px(theme::CHECK_LOG_RULE_WIDTH_PX))
        .border_color(rule)
        .when_some(background, |frame, color| frame.bg(color))
        .child(gutter(
            theme::CHECK_LOG_NUMBER_WIDTH_PX,
            Some(line.number.to_string().into()),
            palette.text_faint,
        ))
        .when(log.timestamps(), |frame| {
            frame.child(gutter(
                theme::CHECK_LOG_TIMESTAMP_WIDTH_PX,
                line.timestamp.clone(),
                palette.ansi_dim,
            ))
        })
        .when(log.step_of(row).is_some(), |frame| frame.child(group_rail()))
        .when(member, |frame| frame.child(group_rail()))
        .child(text);
    match line.group {
        Some(group) if line.kind == CheckLogLineKind::GroupStart => pressable(
            frame,
            review_check_log_group_id(group),
            press(action_click(on_action, ReviewAction::ToggleCheckLogGroup(group))),
        )
        .into_any_element(),
        _ => frame.into_any_element(),
    }
}

fn log_view(props: &CheckLogModal<'_>, log: &CheckLog, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let list_px = flow_width_px(props.scroll);
    let heights = log.row_heights(list_px);
    let window = flow_window(props.scroll, &heights);
    let max_px = log.max_hscroll(list_px);
    let flow = LineFlow {
        x_px: log.flow().x_px(max_px),
        columns: log.wrap_columns(list_px),
        scroll: false,
    };
    let rows: Vec<AnyElement> = window
        .clone()
        .filter_map(|position| match log.visible_row(position)? {
            CheckLogRow::Step(step) => step_row(log, step, on_action),
            CheckLogRow::Line(row) => {
                log.line(row).map(|line| log_row(log, row, line, flow, on_action))
            }
        })
        .collect();
    let hscroll = (!log.flow().wrap()).then(|| HScroll { offset: log.flow().hscroll(), max_px });
    let scrollbar = hscroll.as_ref().and_then(|hscroll| hscrollbar(props.scroll, hscroll));
    let list = flow_list(REVIEW_CHECK_LOG_LIST_ID, props.scroll, &heights, window, rows, hscroll);
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(rgb(palette.surface_sunken))
        .child(list)
        .children(scrollbar)
}

fn footer(log: &CheckLog) -> Div {
    modal_footer()
        .child(if log.truncated() {
            copy::review_check_log_lines(&group_thousands(log.line_count() as u64))
        } else {
            copy::review_check_log_lines_shown_all(&group_thousands(log.line_count() as u64))
        })
        .children(log.fetched_label().map(|label| copy::review_check_log_fetched(&label)))
        .children(log.truncated().then_some(copy::REVIEW_CHECK_LOG_TRUNCATED))
        .child(div().flex_1())
        .child(copy::REVIEW_CHECK_LOG_HINTS)
}
