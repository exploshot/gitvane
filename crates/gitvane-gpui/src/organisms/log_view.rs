use std::ops::Range;
use texts::Caption;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, Entity, FontWeight, HighlightStyle, Hsla, Role, ScrollHandle, SharedString,
    Stateful, StyledText, div, px, rgb, transparent_black,
};
use gpui_base::v_flex;
use gpui_component::input::InputState;
use shared_types::ci_runs::{CiRunState, span_seconds};

use crate::atoms::{
    ActionHandler, ButtonKind, HScroll, LineFlow, action_click, button, control,
    counted_input_field, flow_list, flow_width_px, flow_window, hscrollbar, press, pressable,
    status_dot, wrapped_styled,
};
use crate::copy;
use crate::element_ids::{review_check_log_group_id, review_check_log_step_id};
use crate::model::{
    CheckLog, CheckLogLine, CheckLogLineKind, CheckLogRow, CheckLogSpan, CheckLogTone,
    GROUP_CLOSED_MARK, GROUP_OPEN_MARK, GROUP_SUFFIX_SEPARATOR, GroupHeader, LogFold,
    group_thousands,
};
use crate::organisms::ci_runs::duration_text;
use crate::organisms::ci_state_tone;
use crate::theme;

pub type FoldHandler = ActionHandler<LogFold>;

pub fn log_line_count(log: &CheckLog, cut: bool) -> String {
    let lines = log.line_count();
    let count = group_thousands(lines as u64);
    if cut {
        copy::review_check_log_lines(lines, &count)
    } else {
        copy::review_check_log_lines_shown_all(lines, &count)
    }
}

pub fn log_toggle(
    id: &'static str,
    label: impl Into<Caption>,
    pressed: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label: Caption = label.into();
    let kind = if pressed { ButtonKind::Pressed } else { ButtonKind::Secondary };
    button(kind, id, label, press(on_click))
}

pub fn log_find(find: &Entity<InputState>, log: &CheckLog) -> Div {
    let counter: SharedString =
        if log.query_pending() { SharedString::default() } else { log.find_counter().into() };
    counted_input_field(find, counter)
        .w(px(theme::CHECK_LOG_FIND_WIDTH_PX))
        .flex_shrink_1()
        .min_w_0()
}

fn step_row(log: &CheckLog, index: usize, on_fold: &FoldHandler) -> Option<AnyElement> {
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
    let toggle = press(action_click(on_fold, LogFold::Step(index)));
    let row = control(row, id.clone(), Role::Button, label, toggle);
    Some(row.debug_selector(move || id.to_string()).into_any_element())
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
    on_fold: &FoldHandler,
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
            press(action_click(on_fold, LogFold::Group(group))),
        )
        .into_any_element(),
        _ => frame.into_any_element(),
    }
}

pub fn log_view(
    id: &'static str,
    log: &CheckLog,
    scroll: &ScrollHandle,
    on_fold: &FoldHandler,
) -> Div {
    let palette = theme::palette();
    let list_px = flow_width_px(scroll);
    let heights = log.row_heights(list_px);
    let window = flow_window(scroll, &heights);
    let max_px = log.max_hscroll(list_px);
    let flow = LineFlow {
        x_px: log.flow().x_px(max_px),
        columns: log.wrap_columns(list_px),
        scroll: false,
    };
    let rows: Vec<AnyElement> = window
        .clone()
        .filter_map(|position| match log.visible_row(position)? {
            CheckLogRow::Step(step) => step_row(log, step, on_fold),
            CheckLogRow::Line(row) => {
                log.line(row).map(|line| log_row(log, row, line, flow, on_fold))
            }
        })
        .collect();
    let hscroll = (!log.flow().wrap()).then(|| HScroll { offset: log.flow().hscroll(), max_px });
    let scrollbar = hscroll.as_ref().and_then(|hscroll| hscrollbar(scroll, hscroll));
    let list = flow_list(id, scroll, &heights, window, rows, hscroll);
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(rgb(palette.surface_sunken))
        .child(list)
        .children(scrollbar)
}
