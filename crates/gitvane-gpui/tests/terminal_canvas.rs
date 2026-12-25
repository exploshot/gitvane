use gitvane_gpui::atoms::{GlyphRun, cell_bounds, glyph_runs};
use gitvane_terminal::TerminalCell;
use gpui::{Bounds, point, px, size};

fn narrow(glyph: char) -> TerminalCell {
    TerminalCell { glyph, ..TerminalCell::default() }
}

fn wide_pair(glyph: char) -> [TerminalCell; 2] {
    [
        TerminalCell { glyph, wide: true, ..TerminalCell::default() },
        TerminalCell { wide_spacer: true, ..TerminalCell::default() },
    ]
}

#[test]
fn wide_character_consumes_two_columns_as_a_single_run() {
    let mut cells = vec![narrow('a'), narrow('b')];
    cells.extend(wide_pair('\u{4e2d}'));
    cells.push(narrow('c'));

    let runs = glyph_runs(&cells);

    assert_eq!(
        runs,
        vec![
            GlyphRun { start_column: 0, end_column: 2, width_factor: 1.0 },
            GlyphRun { start_column: 2, end_column: 3, width_factor: 2.0 },
            GlyphRun { start_column: 4, end_column: 5, width_factor: 1.0 },
        ]
    );
}

#[test]
fn hidden_cell_splits_surrounding_runs_without_producing_its_own() {
    let mut cells = vec![narrow('a'), narrow('b')];
    cells.push(TerminalCell { hidden: true, ..TerminalCell::default() });
    cells.push(narrow('c'));

    let runs = glyph_runs(&cells);

    assert_eq!(
        runs,
        vec![
            GlyphRun { start_column: 0, end_column: 2, width_factor: 1.0 },
            GlyphRun { start_column: 3, end_column: 4, width_factor: 1.0 },
        ]
    );
}

#[test]
fn the_column_after_a_wide_character_keeps_its_own_grid_offset() {
    let area = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(400.0)));
    let (cell_width, cell_height) = (10.0, 20.0);

    let wide_column_bounds = cell_bounds(area, 2, 3, 1, cell_width, cell_height);
    let next_column_bounds = cell_bounds(area, 4, 3, 1, cell_width, cell_height);

    assert_eq!(wide_column_bounds.origin, point(px(20.0), px(60.0)));
    assert_eq!(next_column_bounds.origin, point(px(40.0), px(60.0)));
    assert_eq!(next_column_bounds.size, size(px(10.0), px(20.0)));
}

#[test]
fn cursor_cell_bounds_follow_the_reported_cursor_position() {
    let area = Bounds::new(point(px(4.0), px(8.0)), size(px(800.0), px(400.0)));
    let (cell_width, cell_height) = (9.0, 18.0);

    let ime_anchor = cell_bounds(area, 12, 5, 1, cell_width, cell_height);

    assert_eq!(ime_anchor.origin, point(px(4.0 + 12.0 * 9.0), px(8.0 + 5.0 * 18.0)));
    assert_eq!(ime_anchor.size, size(px(9.0), px(18.0)));
}

#[test]
fn a_multi_column_span_keeps_its_origin_at_its_own_column_not_shifted_by_its_width() {
    let area = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(400.0)));
    let (cell_width, cell_height) = (10.0, 20.0);

    let link_start_column = 4;
    let link_columns = 27;
    let link_bounds =
        cell_bounds(area, link_start_column, 3, link_columns, cell_width, cell_height);

    assert_eq!(link_bounds.origin, point(px(40.0), px(60.0)));
    assert_eq!(link_bounds.size, size(px(270.0), px(20.0)));
}

#[test]
fn composing_text_not_at_column_zero_keeps_its_own_column_offset() {
    let area = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(400.0)));
    let (cell_width, cell_height) = (10.0, 20.0);

    let composing_start_column = 6;
    let composing_columns = 3;
    let composing_bounds =
        cell_bounds(area, composing_start_column, 1, composing_columns, cell_width, cell_height);

    assert_eq!(composing_bounds.origin, point(px(60.0), px(20.0)));
    assert_eq!(composing_bounds.size, size(px(30.0), px(20.0)));
}
