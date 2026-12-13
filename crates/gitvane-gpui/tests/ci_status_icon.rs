use gitvane_gpui::atoms::StatusKind;
use gitvane_gpui::model::ci_status_kind;

#[test]
fn finished_neutral_rollups_do_not_read_as_waiting() {
    for rollup in ["cancelled", "skipped"] {
        let kind = ci_status_kind(rollup);
        assert!(kind != StatusKind::Pending, "{rollup}");
        assert!(kind != StatusKind::Running, "{rollup}");
    }
}

#[test]
fn each_ci_state_draws_its_own_status_icon() {
    let kinds = [
        ("success", StatusKind::Success),
        ("failure", StatusKind::Failure),
        ("running", StatusKind::Running),
        ("created", StatusKind::Pending),
    ];
    for (rollup, expected) in kinds {
        assert!(ci_status_kind(rollup) == expected, "{rollup}");
        assert!(expected.icon_name() != StatusKind::Neutral.icon_name(), "{rollup}");
    }
}
