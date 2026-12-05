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
    ButtonKind, HScroll, IconButtonKind, IconName, LineFlow, action_click, button,
    counted_input_field, flow_list, flow_width_px, flow_window, hscroll_bar, icon_button,
    mono_text, press, press_if, pressable, secondary_button, section_title, status_dot,
    wrapped_styled,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_CHECK_LOG_BROWSER_ID, REVIEW_CHECK_LOG_CLOSE_ID, REVIEW_CHECK_LOG_EMPTY_SELECTOR,
    REVIEW_CHECK_LOG_FOLD_ID, REVIEW_CHECK_LOG_LIST_ID, REVIEW_CHECK_LOG_MODAL_SELECTOR,
    REVIEW_CHECK_LOG_NEXT_ERROR_ID, REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID, REVIEW_CHECK_LOG_STEPS_ID,
    REVIEW_CHECK_LOG_TIMESTAMPS_ID, REVIEW_CHECK_LOG_WRAP_ID, review_check_log_group_id,
    review_check_log_step_id,
};
use crate::model::{
    CheckLog, CheckLogLine, CheckLogLineKind, CheckLogPhase, CheckLogSpan, CheckLogTone,
    GROUP_SUFFIX_SEPARATOR, GroupHeader, ReviewCheckState, group_thousands,
};
use crate::molecules::empty_state;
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
    let query_empty = props.log.find().query().is_empty();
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
            .on_escape(move |_: &KeyDownEvent, _, cx| {
                close(
                    if query_empty {
                        ReviewAction::CloseCheckLog
                    } else {
                        ReviewAction::CloseCheckLogFind
                    },
                    cx,
                )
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
        .child(div().flex_none().child(status_dot(state_color(props.state))))
        .child(section_title(log.name().clone()).flex_1().min_w_0().truncate())
        .children(props.state.map(|state| div().flex_none().child(check_badge(state))))
        .children((!facts.is_empty()).then(|| mono_text(facts, palette.text_muted).flex_none()))
        .child(div().flex_none().child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_BROWSER_ID,
            copy::REPO_PR_OPEN_BROWSER,
            press_if(log.url().is_some(), action_click(on_action, ReviewAction::OpenCheckLogUrl)),
        )))
        .child(div().flex_none().child(icon_button(
            REVIEW_CHECK_LOG_CLOSE_ID,
            IconName::X,
            copy::REVIEW_CHECK_LOG_CLOSE,
            IconButtonKind::Chrome,
            press(action_click(on_action, ReviewAction::CloseCheckLog)),
        )))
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

fn find_control(props: &CheckLogModal<'_>) -> Div {
    let log = props.log;
    let counter: SharedString = if log.query_pending() {
        SharedString::default()
    } else {
        copy::find_counter(log.position(), log.hit_count()).into()
    };
    counted_input_field(props.find, counter)
        .w(px(theme::CHECK_LOG_FIND_WIDTH_PX))
        .flex_shrink_1()
        .min_w_0()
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
        .child(find_control(props))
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
        CheckLogPhase::Ready => div()
            .flex()
            .flex_1()
            .min_h_0()
            .children((!log.groups().is_empty()).then(|| outline(log, on_action)))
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

fn outline(log: &CheckLog, on_action: &ReviewHandler) -> Stateful<Div> {
    let palette = theme::palette();
    let rows = log.groups().iter().enumerate().map(|(index, group)| {
        let failing = group.errors > 0;
        let (dot, count, count_color) = if failing {
            (palette.danger, copy::review_check_log_step_errors(group.errors), palette.danger)
        } else {
            (palette.success, group.lines.to_string(), palette.text_faint)
        };
        pressable(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(if failing { palette.danger } else { palette.text_muted }))
                .child(div().flex_none().child(status_dot(dot)))
                .child(div().flex_1().min_w_0().child(group.name.clone()))
                .child(div().flex_none().child(mono_text(count, count_color))),
            review_check_log_step_id(index),
            press(action_click(on_action, ReviewAction::SelectCheckLogGroup(index))),
        )
    });
    div()
        .id(REVIEW_CHECK_LOG_STEPS_ID)
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::CHECK_LOG_OUTLINE_WIDTH_PX))
        .py_2()
        .overflow_y_scroll()
        .border_r_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .children(rows)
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
    let bar = hscroll.and_then(|scroll| hscroll_bar(props.scroll, &scroll));
    let list = flow_list(REVIEW_CHECK_LOG_LIST_ID, props.scroll, &heights, window, rows, hscroll);
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(rgb(palette.surface_sunken))
        .child(list)
        .children(bar)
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
        .text_size(px(theme::CHECK_LOG_FOOTER_TEXT_PX))
        .text_color(rgb(palette.text_faint))
        .child(if log.truncated() {
            copy::review_check_log_lines(&group_thousands(log.line_count() as u64))
        } else {
            copy::review_check_log_lines_shown_all(&group_thousands(log.line_count() as u64))
        })
        .children(log.fetched_label().map(|label| copy::review_check_log_fetched(&label)))
        .children(log.truncated().then_some(copy::REVIEW_CHECK_LOG_TRUNCATED))
        .child(div().flex_1())
        .child(copy::REVIEW_CHECK_LOG_SANITISED)
}
