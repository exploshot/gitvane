#[test]
fn tracker_contract_exports_typed_outcomes_and_nullable_dates() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder().export(ngg::specta_typescript_config(), &output).unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declarations: Vec<_> =
        bindings.lines().filter(|line| line.starts_with("export type ")).collect();
    assert!(declarations.len() > 10);
    for name in [
        "TrackerConnection",
        "RepositoryTrackerBinding",
        "TrackerIssueOutcome",
        "TrackerIssuePreview",
        "TrackerColor",
        "TrackerAssignee",
    ] {
        assert_eq!(
            declarations
                .iter()
                .filter(|line| line.starts_with(&format!("export type {name} =")))
                .count(),
            1,
            "{name}"
        );
    }
    let outcome = declarations
        .iter()
        .find(|line| line.starts_with("export type TrackerIssueOutcome ="))
        .unwrap();
    for kind in ["found", "notFound", "signInRequired", "unavailable"] {
        assert!(outcome.contains(&format!("kind: \"{kind}\"")), "{kind}");
    }
    assert!(outcome.contains("connectionId: string"));
    assert!(outcome.contains("issueId: string"));
    assert!(!outcome.contains("connection_id"));
    assert!(!outcome.contains("issue_id"));
    let issue = declarations
        .iter()
        .find(|line| line.starts_with("export type TrackerIssuePreview ="))
        .unwrap();
    assert!(issue.contains("dueDateMillis: number | null"));
    assert!(issue.contains("resolvedAtMillis: number | null"));
    assert!(issue.contains("assignees: TrackerAssignee[]"));
}
