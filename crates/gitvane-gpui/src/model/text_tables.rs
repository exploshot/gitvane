use crate::symbols;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use texts::Caption;

use git_engine::{TableCell, TableDiff, TableFormat, TableRow};
use git_engine::{diff_table_texts, table_format};
use shared_errors::Result;
use shared_types::{DiffBlob, DiffEncoding, DiffFile, DiffFileStatus, text_safety};

use crate::copy;
use crate::model::diff::{DiffRow, current_path};
use crate::theme;

const ROW_TEXT_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRequest {
    pub path: String,
    pub format: TableFormat,
    pub before: Option<DiffBlob>,
    pub after: Option<DiffBlob>,
}

impl TableRequest {
    pub fn sheet(&self, before: Option<String>, after: Option<String>) -> Option<Arc<TableSheet>> {
        let diff = diff_table_texts(self.format, before.as_deref(), after.as_deref())?;
        Some(Arc::new(TableSheet::new(diff)))
    }
}

pub fn safe_row_text(value: &str) -> String {
    let filtered: String = value
        .replace("\r\n", "\n")
        .replace('\n', symbols::TABLE_LINE_BREAK)
        .chars()
        .filter(|character| !character.is_control() && !text_safety::is_bidi_control(*character))
        .collect();
    if filtered.chars().count() <= ROW_TEXT_LIMIT {
        return filtered;
    }
    let mut truncated: String = filtered.chars().take(ROW_TEXT_LIMIT).collect();
    truncated.push('…');
    truncated
}

pub fn changed_text(
    before: Option<&str>,
    after: Option<&str>,
    empty: impl Into<Caption>,
) -> String {
    let empty: Caption = empty.into();
    match (before, after) {
        (Some(before), Some(after)) if before != after => {
            format!("{}{}{}", safe_row_text(before), symbols::SPACED_ARROW, safe_row_text(after))
        }
        (_, Some(after)) => safe_row_text(after),
        (Some(before), None) => safe_row_text(before),
        (None, None) => empty.to_owned(),
    }
}

pub fn table_cell_text(cell: &TableCell) -> String {
    changed_text(cell.previous.as_deref(), Some(&cell.value), "")
}

pub fn table_width_px(chars: usize, columns: usize) -> f32 {
    chars as f32 * theme::sized(theme::TYPE_ROW_SECONDARY_PX) * theme::MONO_ADVANCE_EM
        + columns as f32 * 2.0 * theme::SPACE_8_PX
}

fn row_changed(row: &TableRow) -> bool {
    row.origin.is_some() || row.changed
}

fn notes(diff: &TableDiff) -> String {
    let Some(summary) = &diff.summary else {
        return String::new();
    };
    let key = summary.key.and_then(|column| diff.columns.get(column));
    let mut notes = vec![match key {
        Some(column) => copy::table_key(&table_cell_text(&column.header)),
        None => copy::TABLE_BY_POSITION.to_owned(),
    }];
    let count = |count: usize, label: fn(usize) -> String| (count > 0).then(|| label(count));
    notes.extend(count(summary.changed_columns, copy::table_changed_columns));
    notes.extend(count(summary.moved_rows, copy::table_moved_rows));
    notes.extend(summary.description_changed.then(|| copy::TABLE_DESCRIPTION_CHANGED.to_owned()));
    notes.join(symbols::TABLE_NOTE_SEPARATOR)
}

#[derive(Debug, PartialEq, Eq)]
pub struct TableSheet {
    pub diff: TableDiff,
    pub chars: Vec<usize>,
    pub notes: String,
}

impl TableSheet {
    fn new(diff: TableDiff) -> Self {
        let length = |cell: &TableCell| {
            let previous = cell.previous.as_ref().map(|previous| previous.chars().count() + 1);
            cell.value.chars().count() + previous.into_iter().sum::<usize>()
        };
        let chars = diff
            .columns
            .iter()
            .enumerate()
            .map(|(column, shown)| {
                diff.rows
                    .iter()
                    .map(|row| length(&row.cells[column]))
                    .fold(length(&shown.header), usize::max)
                    .clamp(theme::TABLE_CELL_MIN_CHARS, theme::TABLE_CELL_MAX_CHARS)
            })
            .collect();
        let notes = notes(&diff);
        Self { diff, chars, notes }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableState {
    Loading,
    Ready(Arc<TableSheet>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSwitch {
    pub file: usize,
    pub state: Option<TableState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableLine {
    Head,
    Body(usize),
    Gap { first: usize, count: u32 },
}

fn path_of(file: &DiffFile) -> String {
    current_path(&file.old_path, &file.new_path)
}

fn table_source(file: &DiffFile) -> Option<TableRequest> {
    let path = path_of(file);
    let format = table_format(&path)?;
    let utf8 = matches!(file.encoding, None | Some(DiffEncoding::Utf8 | DiffEncoding::Utf8Bom));
    let mut blobs = [&file.old_blob, &file.new_blob].into_iter().flatten();
    let binary = file.binary && !blobs.any(|blob| blob.lfs.is_some());
    if binary || !utf8 || file.content_unchanged {
        return None;
    }
    let side = |blob: &Option<DiffBlob>, absent| match file.status == absent {
        true => Some(None),
        false => blob.clone().map(Some),
    };
    Some(TableRequest {
        path,
        format,
        before: side(&file.old_blob, DiffFileStatus::Added)?,
        after: side(&file.new_blob, DiffFileStatus::Deleted)?,
    })
}

#[derive(Default)]
pub struct TextTables {
    states: HashMap<String, TableState>,
    opened: HashSet<(String, usize)>,
}

impl TextTables {
    pub(super) fn show(&mut self, file: &DiffFile, shown: bool) {
        match shown {
            true => {
                self.states.insert(path_of(file), TableState::Loading);
            }
            false => {
                self.hide(&path_of(file));
            }
        }
    }

    pub(super) fn hide(&mut self, path: &str) -> bool {
        self.states.remove(path).is_some()
    }

    pub(super) fn open(&mut self, file: &DiffFile, first: usize) {
        self.opened.insert((path_of(file), first));
    }

    pub(super) fn request(&self, file: &DiffFile) -> Option<TableRequest> {
        let request = table_source(file)?;
        (self.states.get(&request.path) == Some(&TableState::Loading)).then_some(request)
    }

    pub(super) fn admit(&mut self, path: &str, sheet: Result<Arc<TableSheet>>) -> Result<()> {
        if !self.hide(path) {
            return Ok(());
        }
        self.states.insert(path.to_owned(), TableState::Ready(sheet?));
        Ok(())
    }

    pub(super) fn switch(&self, index: usize, file: &DiffFile) -> Option<TableSwitch> {
        let source = table_source(file)?;
        Some(TableSwitch { file: index, state: self.states.get(&source.path).cloned() })
    }

    fn lines(&self, path: &str, sheet: &TableSheet) -> Vec<TableLine> {
        let rows = &sheet.diff.rows;
        let near_change = |index: usize| {
            let end = rows.len().min(index + theme::TABLE_CONTEXT_ROWS + 1);
            let nearby = &rows[index.saturating_sub(theme::TABLE_CONTEXT_ROWS)..end];
            nearby.iter().any(row_changed)
        };
        let mut lines = vec![TableLine::Head];
        let mut index = 0;
        while index < rows.len() {
            let hidden = (index..rows.len()).take_while(|row| !near_change(*row)).count();
            if hidden > 1 && !self.opened.contains(&(path.to_owned(), index)) {
                lines.push(TableLine::Gap { first: index, count: hidden as u32 });
                index += hidden;
            } else {
                let end = index + hidden.max(1);
                lines.extend((index..end).map(TableLine::Body));
                index = end;
            }
        }
        lines
    }

    pub(super) fn rows(&self, index: usize, file: &DiffFile) -> Option<Vec<DiffRow>> {
        if self.states.is_empty() {
            return None;
        }
        let path = path_of(file);
        let TableState::Ready(sheet) = self.states.get(&path)? else {
            return None;
        };
        let lines = self.lines(&path, sheet).into_iter();
        Some(
            lines
                .map(|line| DiffRow::Table { file: index, line, sheet: Arc::clone(sheet) })
                .collect(),
        )
    }
}
