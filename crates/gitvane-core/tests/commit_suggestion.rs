use std::future::ready;
use std::path::PathBuf;

use gitvane_core::commit_suggestion::{
    AmendDiffPlan, CommitSuggestionMaterialRequest, amend_diff_plan, amend_old_message,
    author_style, check_not_merging, gather_commit_suggestion_material, linked_issue,
    material_from_diff, parse_previous_suggestion, parse_suggested_message,
    stored_ticket_from_branch, ticket_from_branch, validate_hint,
};
use shared_errors::{CommitSuggestionRefusal, Error};
use shared_types::commit_suggestion::{CommitSuggestionHint, CommitSuggestionHintKind};
use shared_types::{
    CommitNode, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, GraphPage,
    MessageInsights, MessageUnavailableReason, RepositoryTrackerBinding, Signature,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};

fn signature(email: &str) -> Signature {
    Signature {
        name: "author".to_owned(),
        email: email.to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    }
}

fn commit_node(summary: &str, body: Option<&str>, email: &str) -> CommitNode {
    CommitNode {
        sha: "deadbeef".to_owned(),
        parents: Vec::new(),
        author: signature(email),
        committer: signature(email),
        summary: summary.to_owned(),
        body: body.map(str::to_owned),
    }
}

fn diff_file(
    old_path: Option<&str>,
    new_path: Option<&str>,
    status: DiffFileStatus,
    hunks: Vec<DiffHunk>,
) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: old_path.map(str::to_owned),
        new_path: new_path.map(str::to_owned),
        status,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks,
        content_unchanged: false,
    }
}

fn hunk(lines: Vec<(DiffLineOrigin, &str)>) -> DiffHunk {
    DiffHunk {
        selection: None,
        header: "@@ -1,1 +1,1 @@".to_owned(),
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        lines: lines
            .into_iter()
            .map(|(origin, content)| DiffLine {
                origin,
                old_lineno: None,
                new_lineno: None,
                content: content.to_owned(),
                raw_content: Vec::new(),
            })
            .collect(),
    }
}

fn expect_refusal(error: Error, reason: CommitSuggestionRefusal) {
    match error {
        Error::CommitSuggestion { reason: actual } => assert_eq!(actual, reason),
        other => panic!("expected CommitSuggestion({reason:?}), got {other:?}"),
    }
}

#[test]
fn a_pure_rename_becomes_a_one_line_note() {
    let files =
        vec![diff_file(Some("old.rs"), Some("new.rs"), DiffFileStatus::Renamed, Vec::new())];
    let material = material_from_diff(&files);
    assert_eq!(material.len(), 1);
    let text = String::from_utf8(material[0].content.clone()).expect("utf8");
    assert_eq!(text, "renamed old.rs -> new.rs");
}

#[test]
fn a_rename_with_content_changes_keeps_both_the_note_and_the_hunks() {
    let files = vec![diff_file(
        Some("old.rs"),
        Some("new.rs"),
        DiffFileStatus::Renamed,
        vec![hunk(vec![(DiffLineOrigin::Addition, "fn main() {}")])],
    )];
    let material = material_from_diff(&files);
    let text = String::from_utf8(material[0].content.clone()).expect("utf8");
    assert!(text.starts_with("renamed old.rs -> new.rs\n"));
    assert!(text.contains("+fn main() {}"));
}

#[test]
fn only_a_lock_file_is_recognised_by_the_base_material_rules() {
    let files = vec![diff_file(
        Some("Cargo.lock"),
        Some("Cargo.lock"),
        DiffFileStatus::Modified,
        vec![hunk(vec![(DiffLineOrigin::Addition, "version = \"2\"")])],
    )];
    let material = material_from_diff(&files);
    assert_eq!(material.len(), 1);
    assert_eq!(material[0].path, "Cargo.lock");
    let collected = gitvane_core::ai_help::collect_material(material, 1)
        .expect_err("a tight budget cannot fit any material");
    expect_refusal_ai_help(collected);
}

fn expect_refusal_ai_help(error: Error) {
    match error {
        Error::AiHelp { .. } => {}
        other => panic!("expected an AiHelp refusal, got {other:?}"),
    }
}

#[test]
fn an_oversized_file_is_shortened_as_long_context() {
    let body = "n".repeat(60_000);
    let files = vec![diff_file(
        Some("src/big.rs"),
        Some("src/big.rs"),
        DiffFileStatus::Modified,
        vec![hunk(vec![(DiffLineOrigin::Addition, &body)])],
    )];
    let material = material_from_diff(&files);
    let collected = gitvane_core::ai_help::collect_material(
        material,
        shared_types::ai_help::AI_HELP_MAX_MATERIAL_BYTES,
    )
    .expect("material");
    let entry = collected.shortened.first().expect("shortened entry");
    assert_eq!(entry.path, "src/big.rs");
    assert!(entry.kept_bytes < entry.original_bytes);
}

#[test]
fn amending_a_repository_without_commits_is_refused() {
    expect_refusal(
        gitvane_core::commit_suggestion::check_amend_target(true, None)
            .expect_err("no commit to amend"),
        CommitSuggestionRefusal::NoCommitToAmend,
    );
    gitvane_core::commit_suggestion::check_amend_target(true, Some("deadbeef"))
        .expect("head exists");
    gitvane_core::commit_suggestion::check_amend_target(false, None).expect("not amending");
}

#[test]
fn a_merge_in_progress_is_refused() {
    expect_refusal(
        check_not_merging(true).expect_err("merge in progress"),
        CommitSuggestionRefusal::MergeInProgress,
    );
    check_not_merging(false).expect("no merge in progress");
}

#[test]
fn an_oversized_typed_hint_is_refused() {
    let hint = CommitSuggestionHint {
        kind: CommitSuggestionHintKind::New,
        typed_text: Some(
            "x".repeat(shared_types::commit_suggestion::COMMIT_SUGGESTION_MAX_HINT_BYTES + 1),
        ),
        previous: None,
    };
    expect_refusal(
        validate_hint(&hint).expect_err("oversized"),
        CommitSuggestionRefusal::HintTooLarge,
    );
    let short_hint = CommitSuggestionHint { typed_text: Some("shorter".to_owned()), ..hint };
    validate_hint(&short_hint).expect("within limit");
}

#[test]
fn an_answer_without_a_title_line_is_a_typed_error() {
    expect_refusal(
        parse_suggested_message("just a sentence with no convention").expect_err("malformed"),
        CommitSuggestionRefusal::AnswerMalformed,
    );
}

#[test]
fn a_well_formed_answer_is_parsed_and_untrusted_text_is_cleaned() {
    let raw = "```\nTITLE: feat(core): add thing\nBODY: explains why\nCo-Authored-By: an AI\n```";
    let message = parse_suggested_message(raw).expect("parsed");
    assert_eq!(message.title, "feat(core): add thing");
    assert_eq!(message.body.as_deref(), Some("explains why"));
}

#[test]
fn a_quoted_title_has_its_quotes_removed() {
    let message = parse_suggested_message("TITLE: \"fix: quoted title\"").expect("parsed");
    assert_eq!(message.title, "fix: quoted title");
}

#[test]
fn a_duplicate_title_line_is_malformed() {
    expect_refusal(
        parse_suggested_message("TITLE: one\nTITLE: two").expect_err("duplicate"),
        CommitSuggestionRefusal::AnswerMalformed,
    );
}

#[test]
fn ticket_from_branch_combines_a_bare_number_with_the_single_known_project() {
    let keys = vec!["NGG".to_owned()];
    assert_eq!(ticket_from_branch("feat/4380-suggest-message", &keys), Some("NGG-4380".to_owned()));
    assert_eq!(ticket_from_branch("feat/4380-suggest-message", &[]), None);
    let ambiguous = vec!["NGG".to_owned(), "OTHER".to_owned()];
    assert_eq!(ticket_from_branch("feat/4380-suggest-message", &ambiguous), None);
}

#[test]
fn ticket_from_branch_recognises_a_full_key_already_in_the_branch_name() {
    let keys = vec!["NGG".to_owned()];
    assert_eq!(ticket_from_branch("fix/NGG-99-bug", &keys), Some("NGG-99".to_owned()));
}

#[test]
fn stored_ticket_from_branch_prefers_the_bound_tracker_prefix() {
    let bindings = vec![RepositoryTrackerBinding {
        repository_path: "repo".to_owned(),
        connection_id: "connection".to_owned(),
        prefixes: vec!["NGG".to_owned()],
    }];
    assert_eq!(
        stored_ticket_from_branch("feat/4380-suggest-message", &bindings),
        Some("NGG-4380".to_owned())
    );
    assert_eq!(stored_ticket_from_branch("feat/4380-suggest-message", &[]), None);
    assert_eq!(
        stored_ticket_from_branch("fix/NGG-99-bug", &[]),
        Some("NGG-99".to_owned()),
        "a fully written ticket key needs no bound prefix"
    );
}

#[test]
fn parse_previous_suggestion_reads_title_and_body() {
    let message = parse_previous_suggestion("fix: title\n\nbody text").expect("parsed");
    assert_eq!(message.title, "fix: title");
    assert_eq!(message.body.as_deref(), Some("body text"));

    let title_only = parse_previous_suggestion("fix: title only").expect("parsed");
    assert_eq!(title_only.title, "fix: title only");
    assert_eq!(title_only.body, None);
}

#[test]
fn parse_previous_suggestion_rejects_an_empty_title() {
    expect_refusal(
        parse_previous_suggestion("\n\nbody").expect_err("empty title"),
        CommitSuggestionRefusal::PreviousSuggestionMalformed,
    );
}

#[test]
fn linked_issue_prefers_a_bound_prefix_over_the_branch_sample() {
    let bindings = vec![RepositoryTrackerBinding {
        repository_path: "repo".to_owned(),
        connection_id: "connection".to_owned(),
        prefixes: vec!["NGG".to_owned()],
    }];
    assert_eq!(
        linked_issue(Some("feat/4380-suggest-message"), &bindings, &["OTHER".to_owned()]),
        Some("NGG-4380".to_owned())
    );
    assert_eq!(
        linked_issue(Some("feat/4380-suggest-message"), &[], &["NGG".to_owned()]),
        Some("NGG-4380".to_owned()),
        "falls back to the sampled ticket keys when nothing is bound"
    );
    assert_eq!(linked_issue(Some("feat/4380-suggest-message"), &[], &[]), None);
    assert_eq!(
        linked_issue(None, &bindings, &["NGG".to_owned()]),
        None,
        "a detached HEAD has no branch to read a ticket from"
    );
}

#[test]
fn amend_old_message_joins_summary_and_body_only_when_the_body_is_not_blank() {
    assert_eq!(amend_old_message("fix: thing", None), "fix: thing");
    assert_eq!(amend_old_message("fix: thing", Some("")), "fix: thing");
    assert_eq!(amend_old_message("fix: thing", Some("why")), "fix: thing\n\nwhy");
}

#[test]
fn amend_diff_plan_picks_the_parent_when_one_exists() {
    assert_eq!(
        amend_diff_plan("head-sha", Some("parent-sha")),
        AmendDiffPlan::SingleParent { old_sha: "parent-sha".to_owned() }
    );
    assert_eq!(
        amend_diff_plan("head-sha", None),
        AmendDiffPlan::NoParent { new_sha: "head-sha".to_owned() }
    );
}

fn empty_graph_page(nodes: Vec<CommitNode>) -> GraphPage {
    GraphPage {
        snapshot_id: String::new(),
        refs: Vec::new(),
        nodes,
        layout: Vec::new(),
        opening_rails: Vec::new(),
        open_lanes: Default::default(),
        next_cursor: None,
        has_more: false,
    }
}

fn no_rules_insights(ticket_keys: Vec<String>) -> MessageInsights {
    MessageInsights {
        ticket_keys,
        ..MessageInsights::unavailable(MessageUnavailableReason::Repository)
    }
}

fn material_request(amend: bool, head_sha: Option<&str>) -> CommitSuggestionMaterialRequest {
    CommitSuggestionMaterialRequest {
        amend,
        head_sha: head_sha.map(str::to_owned),
        identity_email: Some("a@example.test".to_owned()),
        branch: Some("feat/4380-suggest-message".to_owned()),
        bindings: Vec::new(),
        hint: CommitSuggestionHint {
            kind: CommitSuggestionHintKind::New,
            typed_text: None,
            previous: None,
        },
    }
}

#[tokio::test]
async fn gathering_plain_material_reads_the_working_diff_and_skips_the_amend_history() {
    let files = vec![diff_file(
        Some("src/lib.rs"),
        Some("src/lib.rs"),
        DiffFileStatus::Modified,
        vec![hunk(vec![(DiffLineOrigin::Addition, "fn added() {}")])],
    )];
    let read = move |_path: PathBuf, operation: ReadOperation| {
        let result = match operation {
            ReadOperation::CommitMessageRules {} => ReadResult::CommitMessageRules(Vec::new()),
            ReadOperation::MessageInsights { .. } => {
                ReadResult::MessageInsights(no_rules_insights(vec!["NGG".to_owned()]))
            }
            ReadOperation::GraphPage { .. } => ReadResult::GraphPage(empty_graph_page(Vec::new())),
            ReadOperation::Diff { target } => {
                assert_eq!(target, shared_types::DiffTarget::IndexToHead);
                ReadResult::Diff(files.clone())
            }
            other => panic!("unexpected read in a plain-change gather: {other:?}"),
        };
        ready(Ok::<ReadResult, Error>(result))
    };
    let material = gather_commit_suggestion_material(
        PathBuf::from("/repo"),
        material_request(false, None),
        read,
    )
    .await
    .expect("plain material gathers");
    assert!(material.instruction.contains("NGG-4380"));
    assert_eq!(material.material.len(), 1);
    assert_eq!(material.material[0].path, "src/lib.rs");
    assert!(String::from_utf8_lossy(&material.material[0].content).contains("fn added() {}"));
}

#[tokio::test]
async fn gathering_amend_material_without_a_head_commit_is_refused() {
    let read = |_path: PathBuf, _operation: ReadOperation| {
        ready(Ok::<ReadResult, Error>(ReadResult::GraphPage(empty_graph_page(Vec::new()))))
    };
    let outcome = gather_commit_suggestion_material(
        PathBuf::from("/repo"),
        material_request(true, None),
        read,
    )
    .await;
    expect_refusal(
        outcome.expect_err("amend needs a head commit"),
        CommitSuggestionRefusal::NoCommitToAmend,
    );
}

#[tokio::test]
async fn gathering_amend_material_reads_the_single_parent_diff_and_the_old_message() {
    let head_commit = CommitNode {
        sha: "head-sha".to_owned(),
        parents: vec!["parent-sha".to_owned()],
        author: signature("a@example.test"),
        committer: signature("a@example.test"),
        summary: "fix: old summary".to_owned(),
        body: Some("why it was done".to_owned()),
    };
    let amend_files = vec![diff_file(
        Some("src/lib.rs"),
        Some("src/lib.rs"),
        DiffFileStatus::Modified,
        vec![hunk(vec![(DiffLineOrigin::Addition, "fn amended() {}")])],
    )];
    let read = move |_path: PathBuf, operation: ReadOperation| {
        let result = match operation {
            ReadOperation::CommitMessageRules {} => ReadResult::CommitMessageRules(Vec::new()),
            ReadOperation::MessageInsights { .. } => {
                ReadResult::MessageInsights(no_rules_insights(Vec::new()))
            }
            ReadOperation::GraphPage { request } if request.seed_filter.is_some() => {
                ReadResult::GraphPage(empty_graph_page(vec![head_commit.clone()]))
            }
            ReadOperation::GraphPage { .. } => ReadResult::GraphPage(empty_graph_page(Vec::new())),
            ReadOperation::Diff { target } => {
                assert_eq!(
                    target,
                    shared_types::DiffTarget::TreeToIndex { old_sha: "parent-sha".to_owned() }
                );
                ReadResult::Diff(amend_files.clone())
            }
            other => panic!("unexpected read in an amend gather: {other:?}"),
        };
        ready(Ok::<ReadResult, Error>(result))
    };
    let material = gather_commit_suggestion_material(
        PathBuf::from("/repo"),
        material_request(true, Some("head-sha")),
        read,
    )
    .await
    .expect("amend material gathers");
    assert!(material.instruction.contains("fix: old summary"));
    assert!(material.instruction.contains("why it was done"));
    assert_eq!(material.material[0].path, "src/lib.rs");
}

#[test]
fn author_style_detects_rare_bodies_and_non_ascii_subjects() {
    let commits = vec![
        commit_node("ändere die Nachricht", None, "a@example.test"),
        commit_node("ändere mehr", Some("mit Erklärung"), "a@example.test"),
    ];
    let style = author_style(&commits);
    assert!(style.mostly_non_ascii);
    assert_eq!(style.body_ratio_percent, 50);
    assert_eq!(author_style(&[]).body_ratio_percent, 0);
}
