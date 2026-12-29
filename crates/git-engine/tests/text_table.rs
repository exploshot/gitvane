use git_engine::{TableFormat, TextTable, compare_tables, read_table};
use shared_types::DiffLineOrigin;

fn table(columns: &[&str], rows: &[&[&str]]) -> TextTable {
    let owned = |cells: &[&str]| cells.iter().map(|cell| (*cell).to_owned()).collect();
    TextTable {
        columns: owned(columns),
        description: String::new(),
        rows: rows.iter().map(|row| owned(row)).collect(),
    }
}

#[test]
fn reads_quotes_line_breaks_ragged_rows_and_described_tables() {
    let text = "\u{feff}id,note\r\n1,\"a \"\"b\"\"\nc\"\r\n2\r\n";
    assert_eq!(
        read_table(TableFormat::Comma, text),
        Some(table(&["id", "note"], &[&["1", "a \"b\"\nc"], &["2", ""]]))
    );
    assert_eq!(read_table(TableFormat::Comma, "a\n\"open"), None);
    let described = "//Table File, Version 1\nTable Description:\nkey|int|0\nname|text|-\n\
                     Data:\n1|one\n";
    let mut expected = table(&["key", "name"], &[&["1", "one"]]);
    expected.description = "//Table File, Version 1\nkey|int|0\nname|text|-".to_owned();
    assert_eq!(read_table(TableFormat::Described, described), Some(expected));
    assert_eq!(read_table(TableFormat::Described, "Data:\n1|one\n"), None);
}

#[test]
fn matches_rows_by_the_first_unique_column_and_marks_changed_cells() {
    let before = table(&["kind", "id", "size"], &[&["a", "1", "5"], &["a", "2", "6"]]);
    let after = table(&["kind", "id", "size"], &[&["a", "2", "7"], &["a", "3", "8"]]);
    let diff = compare_tables(Some(&before), Some(&after));
    assert_eq!(diff.summary.as_ref().unwrap().key, Some(1));
    let origins: Vec<Option<DiffLineOrigin>> = diff.rows.iter().map(|row| row.origin).collect();
    assert_eq!(origins, [Some(DiffLineOrigin::Deletion), None, Some(DiffLineOrigin::Addition)]);
    let previous: Vec<Option<&str>> =
        diff.rows[1].cells.iter().map(|cell| cell.previous.as_deref()).collect();
    assert_eq!(previous, [None, None, Some("6")]);
}
