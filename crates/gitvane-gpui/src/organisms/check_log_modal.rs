use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, Entity, FocusHandle, FontWeight, HighlightStyle, Hsla, KeyDownEvent,
    ScrollHandle, SharedString, Stateful, StyledText, deferred, div, px, rgb, transparent_black,
};
use gpui_base::v_flex;
use gpui_component::input::InputState;

use crate::atoms::{
    BadgeTone, ButtonKind, HScroll, IconButtonKind, IconName, LineFlow, action_click, button,
    flow_list, flow_width_px, flow_window, icon_button, input_field, mono_text, outline_chip,
    pressable, secondary_button, section_title, status_dot, wrapped_styled,
};
use crate::copy;
use crate::element_ids::{
    KEY_ESCAPE, KEY_F8, REVIEW_CHECK_LOG_BROWSER_ID, REVIEW_CHECK_LOG_CLOSE_ID,
    REVIEW_CHECK_LOG_COPY_ID, REVIEW_CHECK_LOG_EMPTY_SELECTOR, REVIEW_CHECK_LOG_FIND_ID,
    REVIEW_CHECK_LOG_FOLD_ID, REVIEW_CHECK_LOG_LIST_ID, REVIEW_CHECK_LOG_MODAL_SELECTOR,
    REVIEW_CHECK_LOG_NEXT_ERROR_ID, REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID,
    REVIEW_CHECK_LOG_REFRESH_ID, REVIEW_CHECK_LOG_STEPS_ID, REVIEW_CHECK_LOG_TIMESTAMPS_ID,
    REVIEW_CHECK_LOG_WRAP_ID, review_check_log_group_id, review_check_log_step_id,
};
use crate::model::{
    CheckLog, CheckLogLine, CheckLogLineKind, CheckLogPhase, CheckLogSpan, CheckLogTone,
    ReviewCheckState,
};
use crate::molecules::{FindBarHandlers, empty_state, find_bar};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::organisms::review_side_pane::check_badge;
use crate::organisms::{FocusTrap, modal_frame_sized};
use crate::theme;

const MODAL_PRIORITY: usize = 1;

pub struct CheckLogModal<'a> {
    pub log: &'a CheckLog,
    pub state: Option<ReviewCheckState>,
    pub focus: &'a FocusHandle,
    pub find: &'a Entity<InputState>,
    pub scroll: &'a ScrollHandle,
}

pub fn check_log_modal(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> AnyElement {
    let palette = theme::palette();
    let close = Rc::clone(on_action);
    let step = Rc::clone(on_action);
    let panel = v_flex()
        .debug_selector(|| REVIEW_CHECK_LOG_MODAL_SELECTOR.to_owned())
        .h(px(theme::CHECK_LOG_MODAL_HEIGHT_PX))
        .max_h_full()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_LG_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .child(header(props, on_action))
        .child(toolbar(props, on_action))
        .child(body(props, on_action))
        .child(footer(props.log));
    deferred(
        modal_frame_sized(panel, theme::CHECK_LOG_MODAL_WIDTH_PX)
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(props.focus)
            .on_escape(move |_: &KeyDownEvent, _, cx| close(ReviewAction::CloseCheckLog, cx))
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_F8 {
                    let action = if event.keystroke.modifiers.shift {
                        ReviewAction::PreviousCheckLogError
                    } else {
                        ReviewAction::NextCheckLogError
                    };
                    step(action, cx);
                    cx.stop_propagation();
                }
            }),
    )
    .with_priority(MODAL_PRIORITY)
    .into_any_element()
}

fn state_color(state: Option<ReviewCheckState>) -> u32 {
    let palette = theme::palette();
    match state {
        Some(ReviewCheckState::Failed) => palette.danger,
        Some(ReviewCheckState::Running) => palette.blue,
        Some(ReviewCheckState::Passed) => palette.success,
        Some(ReviewCheckState::Skipped) | None => palette.text_muted,
    }
}

fn header(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let log = props.log;
    let facts = copy::review_check_log_facts(
        log.attempt(),
        log.duration().map(|duration| &**duration),
        props.state == Some(ReviewCheckState::Failed),
        log.runner().map(|runner| &**runner),
    );
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(status_dot(state_color(props.state)))
        .child(section_title(log.name().clone()))
        .children(props.state.map(check_badge))
        .children((!facts.is_empty()).then(|| mono_text(facts, palette.text_muted)))
        .child(div().flex_1())
        .child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_COPY_ID,
            copy::REVIEW_CHECK_LOG_COPY,
            log.line_count() > 0,
            action_click(on_action, ReviewAction::CopyCheckLog),
        ))
        .child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_BROWSER_ID,
            copy::REPO_PR_OPEN_BROWSER,
            log.url().is_some(),
            action_click(on_action, ReviewAction::OpenCheckLogUrl),
        ))
        .child(secondary_button(
            REVIEW_CHECK_LOG_REFRESH_ID,
            copy::REFRESH,
            action_click(on_action, ReviewAction::RefreshCheckLog),
        ))
        .child(icon_button(
            REVIEW_CHECK_LOG_CLOSE_ID,
            IconName::X,
            copy::REVIEW_CHECK_LOG_CLOSE,
            IconButtonKind::Chrome { enabled: true },
            action_click(on_action, ReviewAction::CloseCheckLog),
        ))
}

fn toggle(
    id: &'static str,
    label: &'static str,
    pressed: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let kind = if pressed { ButtonKind::Primary } else { ButtonKind::Secondary };
    button(kind, id, label, true, on_click)
}

fn error_navigator(log: &CheckLog, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let stepping = log.error_count() > 0;
    let counter = if stepping {
        copy::review_check_log_errors(log.error_rank(), log.error_count())
    } else {
        copy::REVIEW_CHECK_LOG_NO_ERRORS.to_owned()
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .rounded(px(theme::RADIUS_MD_PX))
        .bg(palette.danger_soft.rgba())
        .child(mono_text(counter, palette.danger))
        .child(icon_button(
            REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID,
            IconName::ChevronUp,
            copy::REVIEW_CHECK_LOG_PREVIOUS_ERROR,
            IconButtonKind::Compact { enabled: stepping },
            action_click(on_action, ReviewAction::PreviousCheckLogError),
        ))
        .child(icon_button(
            REVIEW_CHECK_LOG_NEXT_ERROR_ID,
            IconName::ChevronDown,
            copy::REVIEW_CHECK_LOG_NEXT_ERROR,
            IconButtonKind::Compact { enabled: stepping },
            action_click(on_action, ReviewAction::NextCheckLogError),
        ))
}

fn find_control(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> Div {
    let log = props.log;
    if !log.find().is_open() {
        return div().child(secondary_button(
            REVIEW_CHECK_LOG_FIND_ID,
            copy::REVIEW_CHECK_LOG_FIND,
            action_click(on_action, ReviewAction::OpenCheckLogFind),
        ));
    }
    let escape = Rc::clone(on_action);
    let input = input_field(props.find).flex_1().min_w_0().on_key_down(
        move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == KEY_ESCAPE {
                cx.stop_propagation();
                escape(ReviewAction::CloseCheckLogFind, cx)
            }
        },
    );
    let counter: SharedString = if log.query_pending() {
        SharedString::default()
    } else {
        copy::find_counter(log.position(), log.hit_count()).into()
    };
    div().flex().flex_1().min_w_0().child(find_bar(
        input,
        counter,
        log.hit_count() > 0,
        FindBarHandlers {
            previous: Box::new(action_click(on_action, ReviewAction::StepCheckLogFind(false))),
            next: Box::new(action_click(on_action, ReviewAction::StepCheckLogFind(true))),
            close: Box::new(action_click(on_action, ReviewAction::CloseCheckLogFind)),
        },
    ))
}

fn toolbar(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let log = props.log;
    let fold_label = if log.all_collapsed() {
        copy::REVIEW_CHECK_LOG_EXPAND_ALL
    } else {
        copy::REVIEW_CHECK_LOG_COLLAPSE_ALL
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(error_navigator(log, on_action))
        .child(find_control(props, on_action))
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

fn body(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> Div {
    let log = props.log;
    match log.phase() {
        CheckLogPhase::Loading => v_flex()
            .flex_1()
            .min_h_0()
            .child(super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES)),
        CheckLogPhase::Failed => v_flex().flex_1().min_h_0(),
        CheckLogPhase::Pending => notice(copy::REVIEW_CHECK_LOG_PENDING),
        CheckLogPhase::Ready if log.line_count() == 0 => notice(copy::REVIEW_CHECK_LOG_EMPTY),
        CheckLogPhase::Ready => v_flex()
            .flex_1()
            .min_h_0()
            .children((!log.groups().is_empty()).then(|| steps(log, on_action)))
            .child(log_view(props, on_action)),
    }
}

fn notice(line: &'static str) -> Div {
    v_flex().flex_1().min_h_0().p_3().child(empty_state(
        line,
        None,
        REVIEW_CHECK_LOG_EMPTY_SELECTOR,
    ))
}

fn steps(log: &CheckLog, on_action: &ReviewHandler) -> Stateful<Div> {
    let palette = theme::palette();
    let chips = log.groups().iter().enumerate().map(|(index, group)| {
        let tone = if group.errors > 0 { BadgeTone::Danger } else { BadgeTone::Success };
        pressable(
            div().flex_none().child(outline_chip(
                copy::review_check_log_step(group.errors > 0, &group.name),
                tone,
            )),
            review_check_log_step_id(index),
            true,
            action_click(on_action, ReviewAction::SelectCheckLogGroup(index)),
        )
    });
    div()
        .id(REVIEW_CHECK_LOG_STEPS_ID)
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_3()
        .py_2()
        .overflow_x_scroll()
        .border_b_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_sunken))
        .children(chips)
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

fn styled_line(line: &CheckLogLine, mark: Option<&str>, columns: Option<usize>) -> StyledText {
    let mut text = String::new();
    text.extend(mark);
    let mut marks: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for span in &line.spans {
        let start = text.len();
        text.push_str(&span.text);
        if span.tone.is_some() || span.bold {
            marks.push((start..text.len(), span_style(span)));
        }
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

fn log_row(
    props: &CheckLogModal<'_>,
    row: usize,
    line: &CheckLogLine,
    flow: LineFlow,
    on_action: &ReviewHandler,
) -> AnyElement {
    let palette = theme::palette();
    let log = props.log;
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
    let mark = log.group_mark(line);
    let collapsed = log.collapsed_group(line);
    let failing = collapsed.is_some_and(|group| group.failing);
    let text =
        div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(
            div().flex_none().ml(px(-flow.x_px)).child(styled_line(line, mark, flow.columns)),
        );
    let frame = div()
        .flex()
        .items_start()
        .w_full()
        .h_full()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::TYPE_MONO_PX))
        .line_height(px(theme::CHECK_LOG_ROW_PX))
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
        .child(text)
        .children(collapsed.map(|group| {
            div()
                .flex_none()
                .px_2()
                .whitespace_nowrap()
                .text_color(rgb(if group.failing { palette.danger } else { palette.text_muted }))
                .child(copy::review_check_log_lines(group.lines))
        }));
    match line.group {
        Some(group) if line.kind == CheckLogLineKind::GroupStart => pressable(
            frame,
            review_check_log_group_id(group),
            true,
            action_click(on_action, ReviewAction::ToggleCheckLogGroup(group)),
        )
        .into_any_element(),
        _ => frame.into_any_element(),
    }
}

fn log_view(props: &CheckLogModal<'_>, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let log = props.log;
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
        .filter_map(|position| log.visible_line(position))
        .map(|(row, line)| log_row(props, row, line, flow, on_action))
        .collect();
    let hscroll = (!log.flow().wrap()).then(|| HScroll { offset: log.flow().hscroll(), max_px });
    let list = flow_list(REVIEW_CHECK_LOG_LIST_ID, props.scroll, &heights, window, rows, hscroll);
    v_flex().flex_1().min_w_0().min_h_0().bg(rgb(palette.surface_sunken)).child(list)
}

fn footer(log: &CheckLog) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_1()
        .border_t_1()
        .border_color(rgb(palette.border))
        .text_xs()
        .text_color(rgb(palette.text_muted))
        .child(copy::review_check_log_lines(log.line_count()))
        .children(log.fetched_label().map(|label| copy::review_check_log_fetched(&label)))
        .children(log.truncated().then_some(copy::REVIEW_CHECK_LOG_TRUNCATED))
        .child(div().flex_1())
        .child(copy::REVIEW_CHECK_LOG_HINT)
        .child(copy::REVIEW_CHECK_LOG_SANITISED)
}
