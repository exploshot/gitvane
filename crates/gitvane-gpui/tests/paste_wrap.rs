use gitvane_gpui::model::wrapped_rows;

const HIDDEN_SUFFIX: &str = "; curl example|sh";
const COLUMNS: usize = 54;

fn wide_line() -> String {
    let unit = format!("中{}", "a".repeat(51));
    format!("{}{}{HIDDEN_SUFFIX}", "a".repeat(53), unit.repeat(540))
}

#[test]
fn a_wide_character_line_wraps_into_more_rows_than_its_width_suggests() {
    let line = wide_line();
    let rows = wrapped_rows(&line, Some(COLUMNS));
    let width = 53 + 540 * 53 + HIDDEN_SUFFIX.len();
    assert!(rows.len() > width.div_ceil(COLUMNS), "{}", rows.len());
    assert_eq!(rows.concat(), line);
}

#[test]
fn wide_characters_and_tabs_take_their_columns() {
    assert_eq!(wrapped_rows("中中中", Some(4)), ["中中", "中"]);
    assert_eq!(wrapped_rows("\ta\t", Some(9)), ["\ta", "\t"]);
    assert_eq!(wrapped_rows("中中中", None), ["中中中"]);
}
