use review_analysis::parse_hunk_header;
use shared_errors::{Error, Result};
use shared_types::{DiffHunk, DiffLine, DiffLineOrigin};

const HUNK_HEADER_PREFIX: &str = "@@ ";
const NO_NEWLINE_MARKER: &str = "\\ No newline at end of file";
const LINE_BREAK: char = '\n';
const ADDITION_MARKER: char = '+';
const DELETION_MARKER: char = '-';
const CONTEXT_MARKER: char = ' ';
const MAX_LINE_NUMBER: u64 = u32::MAX as u64;
const EMPTY_ROW: &str = "provider patch contains an empty row inside a hunk";
const UNKNOWN_ROW: &str = "provider patch contains a row with an unknown prefix";
const MISPLACED_MARKER: &str = "provider patch has a misplaced no-newline marker";
const LINE_NUMBER_RANGE: &str = "provider patch line number is out of range";
const MISSING_HUNK: &str = "provider patch has no hunk header";
const UNEXPECTED_PREAMBLE: &str = "provider patch has text before its first hunk header";
const FILE_HEADER_PREFIXES: [&str; 13] = [
    "diff --git",
    "index ",
    "--- ",
    "+++ ",
    "new file mode",
    "deleted file mode",
    "old mode",
    "new mode",
    "similarity index",
    "rename from",
    "rename to",
    "copy from",
    "copy to",
];
const BINARY_ROW_PREFIX: &str = "Binary files ";
const BINARY_ROW_SUFFIX: &str = " differ";
const COUNT_MISMATCH: &str = "provider patch hunk lines do not match its header counts";

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn is_header(row: &str) -> bool {
    row.starts_with(HUNK_HEADER_PREFIX)
}

fn is_file_header(row: &str) -> bool {
    FILE_HEADER_PREFIXES.iter().any(|prefix| row.starts_with(prefix))
}

fn is_binary_row(row: &str) -> bool {
    row.starts_with(BINARY_ROW_PREFIX) && row.ends_with(BINARY_ROW_SUFFIX)
}

fn valid_range(start: u32, count: u32) -> bool {
    let (start, count) = (u64::from(start), u64::from(count));
    count == 0 || (start > 0 && count - 1 <= MAX_LINE_NUMBER - start)
}

fn line_number(cursor: u64) -> Result<u32> {
    if cursor == 0 {
        return Err(invalid(LINE_NUMBER_RANGE));
    }
    u32::try_from(cursor).map_err(|_| invalid(LINE_NUMBER_RANGE))
}

fn diff_line(
    origin: DiffLineOrigin,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    text: &str,
) -> DiffLine {
    let mut content = String::with_capacity(text.len() + 1);
    content.push_str(text);
    content.push(LINE_BREAK);
    DiffLine { origin, old_lineno, new_lineno, raw_content: content.as_bytes().to_vec(), content }
}

fn strip_trailing_line_break(line: &mut DiffLine) {
    if line.content.ends_with(LINE_BREAK) {
        line.content.pop();
        line.raw_content = line.content.as_bytes().to_vec();
    }
}

struct Cursors {
    old: u64,
    new: u64,
}

fn push_row(lines: &mut Vec<DiffLine>, cursors: &mut Cursors, row: &str) -> Result<()> {
    if row == NO_NEWLINE_MARKER {
        let last = lines.last_mut().ok_or_else(|| invalid(MISPLACED_MARKER))?;
        strip_trailing_line_break(last);
        return Ok(());
    }
    let mut characters = row.chars();
    let marker = characters.next().ok_or_else(|| invalid(EMPTY_ROW))?;
    let text = characters.as_str();
    match marker {
        ADDITION_MARKER => {
            lines.push(diff_line(
                DiffLineOrigin::Addition,
                None,
                Some(line_number(cursors.new)?),
                text,
            ));
            cursors.new += 1;
        }
        DELETION_MARKER => {
            lines.push(diff_line(
                DiffLineOrigin::Deletion,
                Some(line_number(cursors.old)?),
                None,
                text,
            ));
            cursors.old += 1;
        }
        CONTEXT_MARKER => {
            lines.push(diff_line(
                DiffLineOrigin::Context,
                Some(line_number(cursors.old)?),
                Some(line_number(cursors.new)?),
                text,
            ));
            cursors.old += 1;
            cursors.new += 1;
        }
        _ => return Err(invalid(UNKNOWN_ROW)),
    }
    Ok(())
}

fn parse_hunk(header: &str, body: &[&str], final_row: bool) -> Result<DiffHunk> {
    let (old_start, old_lines, new_start, new_lines) = parse_hunk_header(header.as_bytes())?;
    if !valid_range(old_start, old_lines) || !valid_range(new_start, new_lines) {
        return Err(invalid(LINE_NUMBER_RANGE));
    }
    let mut cursors = Cursors { old: u64::from(old_start), new: u64::from(new_start) };
    let mut lines = Vec::new();
    for (index, row) in body.iter().enumerate() {
        let trailing_break = final_row && index + 1 == body.len() && row.is_empty();
        if !trailing_break {
            push_row(&mut lines, &mut cursors, row)?;
        }
    }
    let consumed_old = cursors.old - u64::from(old_start);
    let consumed_new = cursors.new - u64::from(new_start);
    if consumed_old != u64::from(old_lines) || consumed_new != u64::from(new_lines) {
        return Err(invalid(COUNT_MISMATCH));
    }
    Ok(DiffHunk {
        selection: None,
        header: header.to_owned(),
        old_start,
        old_lines,
        new_start,
        new_lines,
        lines,
    })
}

pub fn parse_provider_patch(patch: Option<&str>) -> Result<Vec<DiffHunk>> {
    let Some(patch) = patch.filter(|patch| !patch.is_empty()) else {
        return Ok(Vec::new());
    };
    let rows: Vec<&str> = patch.split(LINE_BREAK).collect();
    let headers: Vec<usize> =
        rows.iter().enumerate().filter(|(_, row)| is_header(row)).map(|(index, _)| index).collect();
    let Some(&first) = headers.first() else {
        let hunkless =
            rows.iter().all(|row| row.is_empty() || is_file_header(row) || is_binary_row(row));
        return if hunkless { Ok(Vec::new()) } else { Err(invalid(MISSING_HUNK)) };
    };
    if !rows[..first].iter().all(|row| is_file_header(row)) {
        return Err(invalid(UNEXPECTED_PREAMBLE));
    }
    let mut bounds = headers;
    bounds.push(rows.len());
    bounds
        .windows(2)
        .map(|pair| parse_hunk(rows[pair[0]], &rows[pair[0] + 1..pair[1]], pair[1] == rows.len()))
        .collect()
}
