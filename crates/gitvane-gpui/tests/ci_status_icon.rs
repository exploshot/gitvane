use gitvane_gpui::atoms::StatusKind;
use gitvane_gpui::model::ci_status_kind;

const MIN_ROLLUP_ROWS: usize = 6;

#[test]
fn every_ci_rollup_maps_to_its_status_kind() {
    let rows = [
        ("success", StatusKind::Success),
        ("failure", StatusKind::Failure),
        ("running", StatusKind::Running),
        ("created", StatusKind::Pending),
        ("cancelled", StatusKind::Attention),
        ("skipped", StatusKind::Neutral),
    ];
    assert!(rows.len() >= MIN_ROLLUP_ROWS);
    for (rollup, expected) in rows {
        assert!(ci_status_kind(rollup) == expected, "{rollup}");
    }
}
