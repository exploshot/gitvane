use dependency_insights::config_export::{ExportContext, Unavailable, export};
use dependency_insights::policy::{StatusInput, UpdateStatus, evaluate};
use shared_types::{
    DependencyCooldown, DependencyPolicy, DependencyPolicyState, Ecosystem, PolicyKind, PolicyScope,
};

const TODAY: i64 = 100;
const UNTIL: i64 = 110;

fn accepted() -> DependencyPolicyState {
    DependencyPolicyState {
        policies: vec![DependencyPolicy {
            head_kind: PolicyKind::Waiver,
            kind: PolicyKind::Waiver,
            ecosystem: Ecosystem::CratesIo,
            package: "root-pkg".to_owned(),
            manifest: None,
            version: "1.0.0".to_owned(),
            until_day: Some(UNTIL),
            reason: "no fix yet".to_owned(),
            scope: PolicyScope::Repository,
            set_by: "reviewer".to_owned(),
            set_at_day: TODAY,
            next_version: None,
            advisory: Some("SAMPLE-1".to_owned()),
        }],
        cooldown: DependencyCooldown::default(),
    }
}

fn status(current: &str, latest: &str, advisories: &[&str]) -> UpdateStatus {
    let advisories: Vec<String> = advisories.iter().map(|id| (*id).to_owned()).collect();
    let input = StatusInput {
        ecosystem: Ecosystem::CratesIo,
        package: "root-pkg",
        manifest: Some("Cargo.toml"),
        current,
        latest,
        release_day: None,
        advisories: &advisories,
    };
    evaluate(&input, &accepted(), TODAY).expect("status")
}

#[test]
fn an_accepted_risk_ends_on_a_new_advisory_and_on_a_version_change() {
    assert_eq!(
        status("1.0.0", "1.0.0", &["SAMPLE-1"]),
        UpdateStatus::Accepted { until_day: UNTIL }
    );
    assert_eq!(status("1.0.0", "1.0.0", &["SAMPLE-1", "SAMPLE-2"]), UpdateStatus::UpToDate);
    assert_eq!(status("1.0.1", "1.0.1", &["SAMPLE-1"]), UpdateStatus::UpToDate);
    let first = accepted().policies.remove(0);
    let second = DependencyPolicy { version: "2.0.0".to_owned(), ..first.clone() };
    assert!(first.in_group(&first.group()));
    assert!(!first.in_group(&second.group()));
}

#[test]
fn an_accepted_risk_never_hides_a_later_update() {
    assert_eq!(
        status("1.0.0", "1.1.0", &["SAMPLE-1"]),
        UpdateStatus::Vulnerable { cooldown_bypassed: false }
    );
    let context = ExportContext { ecosystems: vec![Ecosystem::CratesIo], ..Default::default() };
    let sections = export(&accepted(), &context, TODAY);
    let refused: Vec<_> =
        sections.iter().filter_map(|section| section.unavailable.as_ref()).collect();
    assert_eq!(refused, [&Unavailable::AcceptedRisk]);
}
