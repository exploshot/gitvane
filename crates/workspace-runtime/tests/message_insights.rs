use shared_types::{CommitNode, RepositoryStatus, Signature, StatusEntry, WorkingTreeStatus};
use shared_types::{MessageAvailability, MessageWarning, TicketPosition};
use workspace_runtime::message_insights::analyze;

const AUTHOR: &str = "Fixture";
const EMAIL: &str = "fixture@example.test";
const STAGED_PATH: &str = "src/editor/composer.rs";

fn node(subject: &str) -> CommitNode {
    let signature = Signature {
        name: AUTHOR.to_owned(),
        email: EMAIL.to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    CommitNode {
        sha: "a".repeat(40),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: subject.to_owned(),
        body: None,
    }
}

fn status(path: &str) -> RepositoryStatus {
    RepositoryStatus {
        head: None,
        head_sha: None,
        detached: false,
        merge_state: None,
        entries: vec![StatusEntry {
            path: path.to_owned(),
            orig_path: None,
            index_status: WorkingTreeStatus::Modified,
            worktree_status: WorkingTreeStatus::Unmodified,
        }],
    }
}

#[test]
fn conventional_repository_suggests_staged_scope_and_warns_without_blocking() {
    let nodes = vec![
        node("feat(editor): add composer"),
        node("fix(editor): keep draft"),
        node("docs(readme): explain commits"),
        node("feat(editor): show suggestion"),
    ];
    let report = analyze(&nodes, &status(STAGED_PATH), Some("unstructured subject"));
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert_eq!(report.conventional_percent, 100);
    assert_eq!(report.suggested_type.as_deref(), Some("feat"));
    assert_eq!(report.suggested_scope.as_deref(), Some("editor"));
    assert_eq!(report.scopes.len(), 2);
    assert!(!report.warnings.is_empty());
    assert!(report.warnings.contains(&MessageWarning::ExpectedConventional));
}

#[test]
fn free_form_repository_does_not_impose_conventional_subjects() {
    let nodes = vec![node("Improve editor"), node("Fix a crash"), node("Refine commit flow")];
    let report = analyze(&nodes, &status(STAGED_PATH), Some("Another plain subject"));
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert!(!report.conventional);
    assert_eq!(report.suggested_type, None);
    assert_eq!(report.warnings.len(), 0);
}

#[test]
fn mostly_free_form_repository_does_not_suggest_its_rare_conventional_type_or_scope() {
    let nodes = vec![
        node("feat(editor): add composer"),
        node("Improve editor"),
        node("Fix a crash"),
        node("Refine commit flow"),
    ];
    let report = analyze(&nodes, &status(STAGED_PATH), None);
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert_eq!(report.conventional_percent, 25);
    assert!(!report.conventional);
    assert_eq!(report.suggested_type, None);
    assert_eq!(report.suggested_scope, None);
}

#[test]
fn staged_test_paths_do_not_override_a_free_form_repository_style() {
    let nodes = vec![
        node("test(editor): cover composer"),
        node("Improve editor"),
        node("Fix a crash"),
        node("Refine commit flow"),
    ];
    let report = analyze(&nodes, &status("tests/composer.spec.ts"), None);
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert_eq!(report.conventional_percent, 25);
    assert!(!report.conventional);
    assert_eq!(report.suggested_type, None);
}

#[test]
fn ticket_prefix_repository_detects_project_and_position() {
    let nodes = vec![
        node("[NGG-1693] feat(editor): inspect messages"),
        node("[NGG-1694] fix(editor): keep draft"),
        node("[NGG-1695] docs(readme): add examples"),
    ];
    let report = analyze(&nodes, &status(STAGED_PATH), Some("feat(editor): improve subject"));
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert_eq!(report.ticket_keys.len(), 1);
    assert_eq!(report.ticket_keys[0], "NGG");
    assert_eq!(report.ticket_position, Some(TicketPosition::Prefix));
    assert!(!report.warnings.is_empty());
    assert!(report.warnings.contains(&MessageWarning::ExpectedTicketPrefix));
    assert_eq!(report.availability, MessageAvailability::Available);
}

#[test]
fn subject_limit_uses_sample_distribution() {
    let nodes = vec![node("feat(editor): short"), node("fix(editor): shorter")];
    let report =
        analyze(&nodes, &status(STAGED_PATH), Some(&format!("feat(editor): {}", "a".repeat(60))));
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert_eq!(report.subject_limit, Some(50));
    assert!(!report.warnings.is_empty());
    assert!(report.warnings.contains(&MessageWarning::SubjectTooLong));
}

#[test]
fn staged_test_paths_override_the_repository_type_mode() {
    let nodes = vec![
        node("feat(editor): add composer"),
        node("feat(editor): add hint"),
        node("test(editor): cover composer"),
    ];
    let report = analyze(&nodes, &status("tests/composer.spec.ts"), None);
    assert!(report.sampled_commits > 0);
    assert_eq!(report.sampled_commits, nodes.len());
    assert_eq!(report.suggested_type.as_deref(), Some("test"));
}

#[test]
fn typed_conventional_subject_suppresses_suggestion_on_local_analysis() {
    let nodes = vec![node("feat(editor): add composer")];
    let report = analyze(&nodes, &status(STAGED_PATH), Some("fix(editor): keep draft"));
    assert!(report.sampled_commits > 0);
    assert_eq!(report.suggested_type, None);
    assert_eq!(report.suggested_scope, None);
    assert!(report.warnings.is_empty());
}
