use std::collections::{HashMap, HashSet, VecDeque};

use shared_types::DiffLineOrigin;

pub(crate) const MAX_TEXT_TABLE_BYTES: usize = crate::file_inspection::MAX_FILE_BYTES;
const MAX_TEXT_TABLE_ROWS: usize = 10_000;
const MAX_TEXT_TABLE_COLUMNS: usize = 256;
const MAX_TEXT_TABLE_CELL_CHARS: usize = 4_096;

const DESCRIBED_FIRST_LINE: &str = "//Table File, Version";
const DESCRIPTION_LINE: &str = "Table Description:";
const DATA_LINE: &str = "Data:";
const DESCRIBED_SEPARATOR: char = '|';
const BYTE_ORDER_MARK: char = '\u{feff}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableFormat {
    Comma,
    Tab,
    Described,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextTable {
    pub columns: Vec<String>,
    pub description: String,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub value: String,
    pub previous: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumn {
    pub origin: Option<DiffLineOrigin>,
    pub header: TableCell,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    pub origin: Option<DiffLineOrigin>,
    pub changed: bool,
    pub cells: Vec<TableCell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSummary {
    pub key: Option<usize>,
    pub changed_columns: usize,
    pub moved_rows: usize,
    pub description_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDiff {
    pub summary: Option<TableSummary>,
    pub columns: Vec<TableColumn>,
    pub rows: Vec<TableRow>,
}

#[derive(Clone, Copy)]
enum Pair {
    Gone(usize),
    New(usize),
    Kept(usize, usize),
}

type Records = (String, Vec<Vec<String>>);

pub fn table_format(path: &str) -> Option<TableFormat> {
    let (_, extension) = path.rsplit_once('.')?;
    [("csv", TableFormat::Comma), ("tsv", TableFormat::Tab), ("dbt", TableFormat::Described)]
        .into_iter()
        .find_map(|(known, format)| extension.eq_ignore_ascii_case(known).then_some(format))
}

pub fn read_table(format: TableFormat, text: &str) -> Option<TextTable> {
    if text.len() > MAX_TEXT_TABLE_BYTES {
        return None;
    }
    let text = text.trim_start_matches(BYTE_ORDER_MARK);
    let (description, records) = match format {
        TableFormat::Comma => (String::new(), delimited(text, ',')?),
        TableFormat::Tab => (String::new(), delimited(text, '\t')?),
        TableFormat::Described => described(text)?,
    };
    shaped(description, records)
}

fn delimited(text: &str, delimiter: char) -> Option<Vec<Vec<String>>> {
    let (mut rows, mut row, mut cell) = (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut closed) = (false, false);
    let mut chars = text.chars().peekable();
    while let Some(next) = chars.next() {
        if quoted {
            match next {
                '"' if chars.next_if_eq(&'"').is_some() => cell.push('"'),
                '"' => (quoted, closed) = (false, true),
                other => cell.push(other),
            }
        } else if next == delimiter {
            row.push(std::mem::take(&mut cell));
            closed = false;
        } else if next == '\n' || (next == '\r' && chars.next_if_eq(&'\n').is_some()) {
            row.push(std::mem::take(&mut cell));
            rows.push(std::mem::take(&mut row));
            closed = false;
        } else if closed {
            return None;
        } else if next == '"' && cell.is_empty() {
            quoted = true;
        } else {
            cell.push(next);
        }
    }
    if quoted {
        return None;
    }
    if closed || !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    Some(rows)
}

fn described(text: &str) -> Option<Records> {
    let mut lines = text.lines();
    let first = lines.next().filter(|first| first.starts_with(DESCRIBED_FIRST_LINE))?;
    lines.find(|line| line.trim_end() == DESCRIPTION_LINE)?;
    let (mut columns, mut description) = (Vec::new(), vec![first]);
    loop {
        let line = lines.next()?.trim_end();
        if line == DATA_LINE {
            break;
        }
        if !line.is_empty() {
            let (name, _) = line.split_once(DESCRIBED_SEPARATOR)?;
            columns.push(name.trim().to_owned());
            description.push(line);
        }
    }
    let width = columns.len();
    let rows = lines.filter(|line| !line.is_empty()).map(|line| {
        let mut cells: Vec<String> = line.split(DESCRIBED_SEPARATOR).map(str::to_owned).collect();
        if cells.len() == width + 1 && cells.last().is_some_and(String::is_empty) {
            cells.pop();
        }
        cells
    });
    Some((description.join("\n"), std::iter::once(columns).chain(rows).collect()))
}

fn shaped(description: String, records: Vec<Vec<String>>) -> Option<TextTable> {
    let width = records.iter().map(Vec::len).fold(0, usize::max);
    let long = |cell: &String| cell.chars().count() > MAX_TEXT_TABLE_CELL_CHARS;
    if records.len() > MAX_TEXT_TABLE_ROWS + 1
        || width > MAX_TEXT_TABLE_COLUMNS
        || records.iter().flatten().any(long)
    {
        return None;
    }
    let mut records = records.into_iter().map(|mut record| {
        record.resize(width, String::new());
        record
    });
    let columns = records.next().into_iter().flatten().collect();
    Some(TextTable { columns, description, rows: records.collect() })
}

pub fn diff_table_texts(
    format: TableFormat,
    before: Option<&str>,
    after: Option<&str>,
) -> Option<TableDiff> {
    let read = |text: Option<&str>| match text {
        Some(text) => read_table(format, text).map(Some),
        None => Some(None),
    };
    Some(compare_tables(read(before)?.as_ref(), read(after)?.as_ref()))
}

fn merged(before: usize, after: &[Option<usize>]) -> Vec<Pair> {
    let mut kept = vec![false; before];
    for index in after.iter().flatten() {
        kept[*index] = true;
    }
    let mut pairs = Vec::new();
    let mut next = 0;
    for (position, matched) in after.iter().enumerate() {
        while next < before && (!kept[next] || matched.is_some_and(|index| next < index)) {
            if !kept[next] {
                pairs.push(Pair::Gone(next));
            }
            next += 1;
        }
        match *matched {
            Some(index) => {
                next = next.max(index + 1);
                pairs.push(Pair::Kept(index, position));
            }
            None => pairs.push(Pair::New(position)),
        }
    }
    pairs.extend((next..before).filter(|index| !kept[*index]).map(Pair::Gone));
    pairs
}

fn moved_count(pairs: &[Pair]) -> usize {
    let mut highest = 0;
    pairs
        .iter()
        .filter(|pair| match **pair {
            Pair::Kept(old, _) => {
                let moved = old < highest;
                highest = highest.max(old);
                moved
            }
            Pair::Gone(_) | Pair::New(_) => false,
        })
        .count()
}

fn matched_by<'a>(
    before: impl Iterator<Item = &'a str>,
    after: impl Iterator<Item = &'a str>,
) -> Vec<Option<usize>> {
    let mut open: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (index, name) in before.enumerate() {
        open.entry(name).or_default().push_back(index);
    }
    after.map(|name| open.get_mut(name).and_then(VecDeque::pop_front)).collect()
}

fn column_matches(before: &TextTable, after: &TextTable) -> Vec<Option<usize>> {
    let mut matches = matched_by(
        before.columns.iter().map(String::as_str),
        after.columns.iter().map(String::as_str),
    );
    let taken: HashSet<usize> = matches.iter().flatten().copied().collect();
    for (position, matched) in matches.iter_mut().enumerate() {
        let renamed = position < before.columns.len() && !taken.contains(&position);
        *matched = matched.or(renamed.then_some(position));
    }
    matches
}

fn values(table: &TextTable, column: usize) -> impl Iterator<Item = &str> {
    table.rows.iter().map(move |row| row[column].as_str())
}

fn unique(table: &TextTable, column: usize) -> bool {
    let mut seen = HashSet::new();
    values(table, column).all(|value| seen.insert(value))
}

fn row_pairs(
    before: &TextTable,
    after: &TextTable,
    columns: &[Pair],
) -> (Option<usize>, Vec<Pair>) {
    let key = columns.iter().enumerate().find_map(|(shown, pair)| match *pair {
        Pair::Kept(old, new) if unique(before, old) && unique(after, new) => {
            Some((shown, old, new))
        }
        _ => None,
    });
    let matches = match key {
        Some((_, old, new)) => matched_by(values(before, old), values(after, new)),
        None => {
            let held = before.rows.len();
            (0..after.rows.len()).map(|row| (row < held).then_some(row)).collect()
        }
    };
    (key.map(|(shown, ..)| shown), merged(before.rows.len(), &matches))
}

pub fn compare_tables(before: Option<&TextTable>, after: Option<&TextTable>) -> TableDiff {
    let empty = TextTable::default();
    let compared = before.is_some() && after.is_some();
    let (before, after) = match (before, after) {
        (Some(before), Some(after)) => (before, after),
        (Some(before), None) => (before, &empty),
        (None, Some(after)) => (&empty, after),
        (None, None) => (&empty, &empty),
    };
    let pairs = merged(before.columns.len(), &column_matches(before, after));
    let columns: Vec<TableColumn> =
        pairs.iter().map(|pair| table_column(before, after, *pair)).collect();
    let (key, row_order) = row_pairs(before, after, &pairs);
    let edited =
        |column: &&TableColumn| column.origin.is_some() || column.header.previous.is_some();
    let summary = compared.then(|| TableSummary {
        key,
        changed_columns: columns.iter().filter(edited).count() + moved_count(&pairs),
        moved_rows: moved_count(&row_order),
        description_changed: before.description != after.description,
    });
    let rows = row_order.iter().map(|row| table_row(before, after, &pairs, *row)).collect();
    TableDiff { summary, columns, rows }
}

fn origin(pair: Pair) -> Option<DiffLineOrigin> {
    match pair {
        Pair::Gone(_) => Some(DiffLineOrigin::Deletion),
        Pair::New(_) => Some(DiffLineOrigin::Addition),
        Pair::Kept(..) => None,
    }
}

fn cell(old: Option<&str>, new: Option<&str>) -> TableCell {
    TableCell {
        value: new.or(old).into_iter().collect(),
        previous: old.zip(new).filter(|(old, new)| old != new).map(|(old, _)| old.to_owned()),
    }
}

fn table_column(before: &TextTable, after: &TextTable, pair: Pair) -> TableColumn {
    let header = match pair {
        Pair::Gone(old) => cell(Some(&before.columns[old]), None),
        Pair::New(new) => cell(None, Some(&after.columns[new])),
        Pair::Kept(old, new) => cell(Some(&before.columns[old]), Some(&after.columns[new])),
    };
    TableColumn { origin: origin(pair), header }
}

fn table_row(before: &TextTable, after: &TextTable, columns: &[Pair], row: Pair) -> TableRow {
    let (old_row, new_row) = match row {
        Pair::Gone(old) => (Some(&before.rows[old]), None),
        Pair::New(new) => (None, Some(&after.rows[new])),
        Pair::Kept(old, new) => (Some(&before.rows[old]), Some(&after.rows[new])),
    };
    let mut changed = false;
    let cells = columns
        .iter()
        .map(|column| {
            let (old, new) = match *column {
                Pair::Gone(old) => (Some(old), None),
                Pair::New(new) => (None, Some(new)),
                Pair::Kept(old, new) => (Some(old), Some(new)),
            };
            let cell = cell(
                old_row.zip(old).map(|(cells, index)| cells[index].as_str()),
                new_row.zip(new).map(|(cells, index)| cells[index].as_str()),
            );
            let one_sided = origin(*column).is_some() && !cell.value.is_empty();
            changed |= one_sided || cell.previous.is_some();
            cell
        })
        .collect();
    TableRow { origin: origin(row), changed, cells }
}
