#[test]
fn tracker_contract_exports_typed_outcomes_details_and_nullable_dates() {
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
        "TrackerStateCategory",
        "TrackerColor",
        "TrackerAssignee",
        "TrackerLinkedIssue",
        "TrackerSubtaskProgress",
        "TrackerLatestComment",
        "ProviderIssue",
        "IssueDetails",
        "IssueComment",
        "IssueRelation",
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
    assert!(issue.contains("descriptionExcerpt: string | null"));
    assert!(issue.contains("reporter: TrackerAssignee | null"));
    assert!(issue.contains("createdAtMillis: number | null"));
    assert!(issue.contains("updatedAtMillis: number | null"));
    assert!(issue.contains("stateCategory: TrackerStateCategory"));
    assert!(issue.contains("linkedIssues: TrackerLinkedIssue[]"));
    assert!(issue.contains("subtaskProgress: TrackerSubtaskProgress | null"));
    assert!(issue.contains("estimateMinutes: number | null"));
    assert!(issue.contains("spentMinutes: number | null"));
    assert!(issue.contains("commentCount: number | null"));
    assert!(issue.contains("latestComment: TrackerLatestComment | null"));
    assert!(issue.contains("details?: IssueDetails | null"));
    let latest_comment = declarations
        .iter()
        .find(|line| line.starts_with("export type TrackerLatestComment ="))
        .unwrap();
    assert!(latest_comment.contains("author: TrackerAssignee | null"));
    let provider_issue =
        declarations.iter().find(|line| line.starts_with("export type ProviderIssue =")).unwrap();
    assert!(provider_issue.contains("updatedAtMillis: number | null"));
    assert!(provider_issue.contains("description: string | null"));
    assert!(provider_issue.contains("commentCount: number | null"));
    assert!(provider_issue.contains("details?: IssueDetails | null"));
    let detail =
        declarations.iter().find(|line| line.starts_with("export type IssueDetails =")).unwrap();
    assert!(detail.contains("comments: IssueComment[] | null"));
    assert!(!detail.contains("customFields"));
    assert!(!bindings.contains("export type IssueCustomField ="));
    assert!(detail.contains("linkedIssues: IssueRelation[] | null"));
    assert!(detail.contains("linkedPullRequests: IssueRelation[] | null"));
}
