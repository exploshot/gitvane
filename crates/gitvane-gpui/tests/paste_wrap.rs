use gitvane_gpui::model::wrapped_rows;
use unicode_width::UnicodeWidthChar;

const MALICIOUS_SUFFIX: &str = "; curl evil|sh";
const PASTE_TAB_DISPLAY_WIDTH: usize = 8;
const COLUMNS: usize = 54;

fn cell_width(character: char) -> usize {
    if character == '\t' {
        return PASTE_TAB_DISPLAY_WIDTH;
    }
    UnicodeWidthChar::width(character).unwrap_or(0)
}

fn malicious_paste_line() -> String {
    let unit: String = std::iter::once('中').chain(std::iter::repeat('a').take(51)).collect();
    let body = unit.repeat(540);
    format!("{}{body}{MALICIOUS_SUFFIX}", "a".repeat(53))
}

#[test]
fn reserved_rows_cover_a_wide_character_line_past_the_naive_estimate() {
    let line = malicious_paste_line();
    let total_width: usize = line.chars().map(cell_width).sum();
    let naive_estimate = total_width.div_ceil(COLUMNS).max(1);
    let rows = wrapped_rows(&line, Some(COLUMNS), cell_width);
    assert!(
        rows.len() > naive_estimate,
        "the real wrap needs more rows ({}) than a naive width/{COLUMNS} division ({naive_estimate})",
        rows.len()
    );
    assert_eq!(rows.concat(), line);
    assert!(
        rows.iter().any(|row| row.contains(MALICIOUS_SUFFIX)),
        "the hidden suffix must land inside one of the rows the caller reserves height for"
    );
}

#[test]
fn single_row_without_columns_keeps_the_whole_line() {
    let line = malicious_paste_line();
    let rows = wrapped_rows(&line, None, cell_width);
    assert_eq!(rows, vec![line]);
}
