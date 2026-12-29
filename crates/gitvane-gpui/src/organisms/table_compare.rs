use std::ops::Range;
use std::rc::Rc;

use git_engine::{TableCell, TableRow};
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::{TooltipExt, line_background, line_foreground, press, table_cell, text_action};
use crate::copy;
use crate::element_ids::{DIFF_TABLE_SELECTOR, diff_context_id, table_cell_id};
use crate::model::{
    ContextIntent, TableLine, TableSheet, safe_row_text, table_cell_text, table_width_px,
};
use crate::molecules::{GapAction, hunk_band, table_row};
use crate::theme;

#[derive(Clone, Copy)]
pub struct TableView {
    pub x_px: f32,
    pub width_px: f32,
}

fn visible(chars: &[usize], view: TableView) -> (Range<usize>, f32) {
    let (mut first, mut end, mut lead, mut left) = (None, 0, 0.0, 0.0);
    for (column, chars) in chars.iter().enumerate() {
        let right = left + table_width_px(*chars, 1);
        if first.is_none() && right > view.x_px {
            (first, lead) = (Some(column), left);
        }
        if left < view.x_px + view.width_px {
            end = column + 1;
        }
        left = right;
    }
    (first.into_iter().fold(end, usize::min)..end, lead)
}

fn marker(row: &TableRow) -> &'static str {
    match row.origin {
        Some(DiffLineOrigin::Addition) => copy::DIFF_MARKER_ADDITION,
        Some(DiffLineOrigin::Deletion) => copy::DIFF_MARKER_DELETION,
        _ if row.changed => copy::TABLE_MARKER_CHANGED,
        _ => copy::DIFF_MARKER_CONTEXT,
    }
}

fn part(value: &str, origin: Option<DiffLineOrigin>) -> Div {
    div()
        .truncate()
        .bg(rgb(line_background(origin)))
        .text_color(rgb(line_foreground(origin)))
        .child(safe_row_text(value))
}

fn cell_body(
    cell: &TableCell,
    chars: usize,
    origin: Option<DiffLineOrigin>,
    id: SharedString,
) -> Div {
    let base = table_cell(chars, line_background(origin));
    let body = match &cell.previous {
        Some(previous) => base
            .child(part(previous, Some(DiffLineOrigin::Deletion)).line_through())
            .child(part(&cell.value, Some(DiffLineOrigin::Addition))),
        None => base.child(part(&cell.value, origin)),
    };
    let text = table_cell_text(cell);
    if text.chars().count() <= chars {
        return body;
    }
    div().flex_none().h_full().child(body.id(id).h_full().hint(text))
}

pub fn table_head(file: usize, sheet: &TableSheet, view: TableView) -> Div {
    let (columns, lead) = visible(&sheet.chars, view);
    let cells = columns
        .map(|column| {
            let shown = &sheet.diff.columns[column];
            let id = table_cell_id(file, None, column);
            cell_body(&shown.header, sheet.chars[column], shown.origin, id)
        })
        .collect();
    table_row(copy::DIFF_MARKER_CONTEXT, theme::palette().surface, view.x_px - lead, cells)
        .debug_selector(|| DIFF_TABLE_SELECTOR.to_owned())
}

pub fn table_line(
    file: usize,
    sheet: &TableSheet,
    line: TableLine,
    view: TableView,
    on_context: &GapAction,
) -> AnyElement {
    match line {
        TableLine::Head => table_head(file, sheet, view).into_any_element(),
        TableLine::Gap { first, count } => {
            let intent = ContextIntent::TableRows;
            let open = Rc::clone(on_context);
            hunk_band()
                .child(text_action(
                    diff_context_id(intent, file, first),
                    copy::diff_context_count(count),
                    press(move |_, _, cx| open(file, first, intent, cx)),
                ))
                .into_any_element()
        }
        TableLine::Body(index) => {
            let row = &sheet.diff.rows[index];
            let (columns, lead) = visible(&sheet.chars, view);
            let cells = columns
                .map(|column| {
                    let origin = row.origin.or(sheet.diff.columns[column].origin);
                    let id = table_cell_id(file, Some(index), column);
                    cell_body(&row.cells[column], sheet.chars[column], origin, id)
                })
                .collect();
            let background = line_background(row.origin);
            table_row(marker(row), background, view.x_px - lead, cells).into_any_element()
        }
    }
}
