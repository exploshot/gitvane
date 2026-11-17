use gitvane_gpui::model::DiffPane;

#[test]
fn toggling_expands_and_collapses_an_open_diff() {
    let mut pane = DiffPane::default();
    assert!(!pane.is_expanded());
    pane.toggle_expanded();
    assert!(pane.is_expanded());
    pane.toggle_expanded();
    assert!(!pane.is_expanded());
}

#[test]
fn collapse_reports_whether_an_expansion_was_cleared() {
    let mut pane = DiffPane::default();
    assert!(!pane.collapse());
    pane.toggle_expanded();
    assert!(pane.collapse());
    assert!(!pane.is_expanded());
    assert!(!pane.collapse());
}

#[test]
fn closing_the_diff_clears_the_expansion_and_reopening_starts_collapsed() {
    let mut pane = DiffPane::default();
    pane.toggle_expanded();
    assert!(pane.set_closed(true));
    assert!(pane.is_closed());
    assert!(!pane.is_expanded());
    assert!(!pane.set_closed(true));
    assert!(pane.set_closed(false));
    assert!(!pane.is_expanded());
}

#[test]
fn a_closed_diff_is_never_expanded() {
    let mut pane = DiffPane::default();
    pane.set_closed(true);
    pane.toggle_expanded();
    assert!(!pane.is_expanded());
}
