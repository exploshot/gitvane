use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};
use gpui_base::v_flex;
use shared_types::agent_runtime::MAX_AGENT_RUN_TEXT_BYTES;
use shared_types::text_safety::{bounded_indented_line, bounded_passage};
use texts::Caption;

use crate::atoms::{caps_title, mono_text, muted_text, offline_markdown};
use crate::copy;
use crate::messages::escape_control;
use crate::model::RunAnswer;
use crate::molecules::content_layout as layout;
use crate::theme::{self, ThemeStyle};

pub struct ReportSuggestion<'a> {
    pub file_path: &'a str,
    pub line: u32,
    pub body: &'a str,
    pub replacement: Option<&'a str>,
    pub actions: Option<AnyElement>,
}

fn prose(id: SharedString, text: &str) -> Div {
    let text = bounded_passage(text, MAX_AGENT_RUN_TEXT_BYTES);
    div().type_primary().child(offline_markdown(id, text))
}

fn code(text: &str) -> Div {
    let palette = theme::palette();
    div().radius_md().p_2().bg(rgb(palette.surface)).children(
        text.lines().map(|line| {
            mono_text(bounded_indented_line(line, MAX_AGENT_RUN_TEXT_BYTES), palette.text)
        }),
    )
}

fn suggestion(id: SharedString, row: ReportSuggestion) -> Div {
    let location = format!(
        "{}{}{}",
        escape_control(row.file_path),
        symbols::LOCAL_REVIEW_LINE_SEPARATOR,
        row.line
    );
    layout::inline(layout::NORMAL)
        .justify_between()
        .py_1()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(muted_text(SharedString::from(location)))
                .child(prose(id, row.body))
                .children(row.replacement.map(code)),
        )
        .children(row.actions)
}

fn audit(id: SharedString, title: impl Into<Caption>, text: &str) -> Div {
    let title: Caption = title.into();
    layout::column(layout::COMPACT).child(caps_title(title)).child(prose(id, text))
}

pub fn review_report(
    id: &str,
    api_audit: &str,
    dependency_audit: &str,
    suggestions: Vec<ReportSuggestion>,
) -> Div {
    let part = |name: &str| SharedString::from(format!("{id}-{name}"));
    let empty = suggestions.is_empty().then(|| muted_text(copy::LOCAL_REVIEW_AGENT_NO_SUGGESTIONS));
    let rows = suggestions
        .into_iter()
        .enumerate()
        .map(|(index, row)| suggestion(part(&index.to_string()), row));
    layout::column(layout::NORMAL)
        .child(
            layout::column(layout::COMPACT)
                .child(caps_title(copy::AGENT_REPORT_SUGGESTIONS))
                .children(empty)
                .children(rows),
        )
        .child(audit(part("api"), copy::AGENT_REPORT_API, api_audit))
        .child(audit(part("dependencies"), copy::AGENT_REPORT_DEPENDENCIES, dependency_audit))
}

pub fn answer_body(id: &SharedString, answer: &RunAnswer) -> Div {
    match answer {
        RunAnswer::Text(text) => {
            div().type_primary().child(offline_markdown(id.clone(), text.clone()))
        }
        RunAnswer::Report(report) => {
            let suggestions = report
                .suggestions
                .iter()
                .map(|suggestion| ReportSuggestion {
                    file_path: &suggestion.file_path,
                    line: suggestion.line,
                    body: &suggestion.body,
                    replacement: suggestion.replacement.as_deref(),
                    actions: None,
                })
                .collect();
            review_report(id, &report.api_audit, &report.dependency_audit, suggestions)
        }
    }
}
