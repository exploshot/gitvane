use gitvane_core::ci_finished::ci_finished;
use shared_types::check_outcome::CheckOutcome;
use shared_types::provider::ProviderCheck;

const HEAD: &str = "head";

fn check(status: &str, conclusion: &str, completed_at: Option<&str>) -> ProviderCheck {
    serde_json::from_value(serde_json::json!({
        "id": status,
        "name": status,
        "status": status,
        "conclusion": conclusion,
        "headOid": HEAD,
        "webUrl": null,
        "completedAt": completed_at
    }))
    .unwrap()
}

#[test]
fn a_running_check_answers_the_same_in_either_order() {
    let checks = [check("completed", "success", None), check("running", "", None)];

    assert_eq!(ci_finished(checks.iter(), HEAD).unwrap(), None);
    assert_eq!(ci_finished(checks.iter().rev(), HEAD).unwrap(), None);
}

#[test]
fn a_superseded_check_does_not_decide_the_outcome() {
    let older = ProviderCheck {
        superseded: true,
        ..check("completed", "failure", Some("2026-12-11T10:00:00Z"))
    };
    let checks = [older, check("completed", "success", Some("2026-12-11T11:00:00Z"))];

    let finished = ci_finished(checks.iter(), HEAD).unwrap().unwrap();

    assert_eq!(finished.outcome, CheckOutcome::Passed);
}
