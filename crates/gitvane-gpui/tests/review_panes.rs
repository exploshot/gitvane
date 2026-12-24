use gitvane_gpui::model::{ReviewPanes, SplitDrag, SplitSide};
use gitvane_gpui::theme;
use gpui::{AppContext as _, TestAppContext};

const WIDE_WINDOW_PX: f32 = 4096.0;
const DRAG_PX: f32 = 3000.0;
const STAGE_PX: f32 = 1200.0;
const OLD_HALF_WINDOW_MULTIPLE: f32 = 4.0;

#[test]
fn pane_widths_and_collapse_survive_stepping_to_the_next_pull_request() {
    let cx = TestAppContext::single();
    let (side, collapsed, fitted) = cx.update(|app| {
        let workspace = app.new(|_| ReviewPanes::default());
        let drag =
            SplitDrag::begin(SplitSide::ReviewSide, 0.0, theme::REVIEW_SIDE_DEFAULT_WIDTH_PX);
        workspace.update(app, |panes, _| {
            panes.layout_mut(SplitSide::ReviewSide).set_width(drag.size_at(-DRAG_PX));
            panes.toggle_tree();
        });
        let stepped = workspace.clone();
        let panes = stepped.read(app);
        (panes.side().width(), panes.tree().is_collapsed(), panes.side_width(WIDE_WINDOW_PX))
    });

    let floor = theme::REVIEW_SIDE_DEFAULT_WIDTH_PX * OLD_HALF_WINDOW_MULTIPLE;
    assert!(side > floor, "{side}");
    assert!(fitted > floor, "{fitted}");
    assert!(collapsed);
}

#[test]
fn a_wide_side_pane_leaves_the_centre_its_minimum_inside_the_stage() {
    let mut panes = ReviewPanes::default();
    panes.layout_mut(SplitSide::ReviewSide).set_width(DRAG_PX);
    let used = panes.tree().rendered_width()
        + theme::PANE_CENTRE_MIN_PX
        + 2.0 * theme::SPLIT_HIT_PX
        + panes.side_width(STAGE_PX);
    assert_eq!(used, STAGE_PX);
}
