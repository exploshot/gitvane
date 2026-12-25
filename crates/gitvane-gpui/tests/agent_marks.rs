use gitvane_gpui::model::{AgentMarks, MarkPlan};

#[test]
fn one_load_per_snapshot_and_none_while_the_setting_is_off() {
    let mut marks = AgentMarks::default();
    let rows = 100;

    let off: Vec<_> = (0..rows).map(|_| marks.plan(false, Some("first"))).collect();
    let on: Vec<_> = (0..rows).map(|_| marks.plan(true, Some("first"))).collect();

    assert_eq!(off, vec![MarkPlan::Idle; rows]);
    assert_eq!(on.iter().filter(|plan| matches!(plan, MarkPlan::Load(_))).count(), 1);
    assert_eq!(marks.plan(false, Some("first")), MarkPlan::Cleared);
}
