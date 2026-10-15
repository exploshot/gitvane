use clap::Parser;
use gitvane_cli::commands::worktree::WorktreeCommand;
use gitvane_cli::{Cli, Command, views};
use serde_json::{Value, json};
use shared_types::provider::{
    ProviderCapability, ProviderCompatibility, ProviderCompatibilityVerdict,
};
use shared_types::{
    DeleteRemoteBranchOutcome, PushOutcome, PushWarning, StaleRemoteUrl, SubmoduleIssue,
    SubmoduleIssueReason, SubmoduleListing, SubmoduleTruncation, SubtreeEntry, SubtreeListing,
    Worktree,
};
use std::process::Command as Process;
use unicode_width::UnicodeWidthStr;

const BOUNDED_REPORT_LIMIT_BYTES: usize = 80;
const BOUNDED_REPORT_TRUNCATION_NOTICE: &str =
    "[report truncated; use --json to inspect the structured result]";

#[test]
fn bounded_report_marks_truncation_without_splitting_unicode() {
    let short = views::bounded_report("界", BOUNDED_REPORT_LIMIT_BYTES);
    assert_eq!(short, "界");
    let long =
        views::bounded_report(&"界".repeat(BOUNDED_REPORT_LIMIT_BYTES), BOUNDED_REPORT_LIMIT_BYTES);
    assert!(long.len() <= BOUNDED_REPORT_LIMIT_BYTES);
    assert!(long.contains(BOUNDED_REPORT_TRUNCATION_NOTICE));
}

fn row(branch: &str, path: &str) -> Value {
    json!({"branchName": branch, "path": path, "headOid": "a".repeat(40), "locked": false, "prunable": false})
}
fn result(rows: Vec<Value>) -> Vec<Worktree> {
    serde_json::from_value(json!(rows)).unwrap()
}

#[test]
fn push_views_show_ignored_hook_warnings() {
    let warnings = vec![PushWarning::IgnoredHook { path: "/repo/hooks/pre-push".into() }];
    let pushed = PushOutcome {
        remote_name: "origin".into(),
        branch_name: "main".into(),
        local_oid: "a".repeat(40),
        advertised_remote_oid: None,
        remote_oid: Some("a".repeat(40)),
        warnings: warnings.clone(),
    };
    let deleted = DeleteRemoteBranchOutcome {
        remote_name: "origin".into(),
        branch_name: "main".into(),
        deleted_remote_oid: "a".repeat(40),
        warnings,
    };
    assert!(views::push(&pushed).contains("hook '/repo/hooks/pre-push' was ignored"));
    assert!(views::push_delete(&deleted).contains("hook '/repo/hooks/pre-push' was ignored"));
}

#[test]
fn push_views_and_json_report_stale_tracking_ref_after_success() {
    let pushed = PushOutcome {
        remote_name: "origin".into(),
        branch_name: "main".into(),
        local_oid: "a".repeat(40),
        advertised_remote_oid: None,
        remote_oid: Some("a".repeat(40)),
        warnings: vec![PushWarning::TrackingRefStale],
    };
    let rendered = views::push(&pushed);
    assert!(rendered.contains("Pushed"));
    assert!(rendered.contains("local remote-tracking ref is stale"));
    assert_eq!(serde_json::to_value(&pushed).unwrap()["warnings"], json!(["trackingRefStale"]));
}

#[test]
fn push_view_labels_old_and_new_remote_oids() {
    let pushed = PushOutcome {
        remote_name: "origin".into(),
        branch_name: "main".into(),
        local_oid: "b".repeat(40),
        advertised_remote_oid: Some("a".repeat(40)),
        remote_oid: Some("b".repeat(40)),
        warnings: vec![],
    };
    let rendered = views::push(&pushed);
    let lines: Vec<_> = rendered.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[1].split_whitespace().collect::<Vec<_>>(),
        ["REMOTE", "BRANCH", "LOCAL", "OLD_REMOTE_OID", "REMOTE_OID"]
    );
    let row: Vec<_> = lines[2].split_whitespace().collect();
    assert_eq!(row.len(), 5);
    assert_eq!(row[0], "origin");
    assert_eq!(row[1], "main");
    assert_eq!(row[2], "b".repeat(40));
    assert_eq!(row[3], "a".repeat(40));
    assert_eq!(row[4], "b".repeat(40));
    let json = serde_json::to_value(&pushed).unwrap();
    assert_eq!(json["advertisedRemoteOid"], "a".repeat(40));
    assert_eq!(json["remoteOid"], "b".repeat(40));
}

#[test]
fn push_view_and_json_report_unknown_remote_oid() {
    let pushed = PushOutcome {
        remote_name: "origin".into(),
        branch_name: "main".into(),
        local_oid: "b".repeat(40),
        advertised_remote_oid: Some("a".repeat(40)),
        remote_oid: None,
        warnings: vec![PushWarning::RemoteOidUnknown],
    };
    let rendered = views::push(&pushed);
    assert!(rendered.contains("(unknown)"));
    assert!(rendered.contains("could not be verified"));
    let json = serde_json::to_value(&pushed).unwrap();
    assert!(json["remoteOid"].is_null());
    assert_eq!(json["warnings"], json!(["remoteOidUnknown"]));
}

#[test]
fn human_view_keeps_requested_first_then_sorts_branch_and_path_without_truncation() {
    let long_path = format!("/repo/{}", "nested-directory/".repeat(20));
    let input = result(vec![
        row("requested", "/requested"),
        row("z", "/z"),
        row("a", "/b"),
        row("a", "/a"),
        row("wide-界", &long_path),
    ]);
    let before = serde_json::to_value(&input).unwrap();
    let output = views::worktrees(&input);
    let lines: Vec<_> = output.lines().collect();
    assert_eq!(lines.len(), before.as_array().unwrap().len() + 2);
    let branches: Vec<_> =
        lines[2..].iter().map(|line| line.split_whitespace().next().unwrap()).collect();
    assert_eq!(branches, ["requested", "a", "a", "wide-界", "z"]);
    assert!(lines[3].ends_with("/a"));
    assert!(lines[4].ends_with("/b"));
    assert!(output.contains(&long_path));
    assert!(!output.contains('\x1b'));
    assert_eq!(serde_json::to_value(input).unwrap(), before);
}

#[test]
fn unicode_columns_align_and_untrusted_controls_are_escaped() {
    let mut flagged = row("界e\u{301}", "/safe/path");
    flagged["locked"] = true.into();
    flagged["prunable"] = true.into();
    let input = result(vec![flagged, row("x\n\x1b[31m\u{202e}\u{061c}", "/bad\tpath\r")]);
    let output = views::worktrees(&input);
    let lines: Vec<_> = output.lines().collect();
    assert_eq!(lines.len(), 4);
    let head_column = UnicodeWidthStr::width(&lines[1][..lines[1].find("HEAD").unwrap()]);
    for line in &lines[2..] {
        let head_at = line.find(&"a".repeat(40)).unwrap();
        assert_eq!(UnicodeWidthStr::width(&line[..head_at]), head_column);
    }
    assert!(output.contains("locked, prunable"));
    assert!(output.contains("\\n\\u{1b}[31m\\u{202e}\\u{61c}"));
    assert!(output.contains("/bad\\tpath\\r"));
    assert!(output.chars().all(|c| !c.is_control() || c == '\n'));
    assert_eq!(views::error("bad\x1b[2J\npath"), "error: bad\\u{1b}[2J\\npath\n");
}

#[test]
fn empty_and_missing_values_are_explicit() {
    assert_eq!(views::worktrees(&result(vec![])), "Worktrees\nNo worktrees.\n");
    let mut detached = row("unused", "/repo");
    detached["branchName"] = Value::Null;
    detached["headOid"] = Value::Null;
    let output = views::worktrees(&result(vec![detached]));
    assert!(output.contains("(no branch)"));
    assert!(output.contains("(none)"));
}

#[test]
fn empty_submodule_listings_with_issues_or_truncation_are_incomplete() {
    let mut listing =
        SubmoduleListing { entries: Vec::new(), truncation: None, issues: Vec::new() };
    assert_eq!(views::submodules(&listing), "Submodules\nNo submodules.\n");

    listing
        .issues
        .push(SubmoduleIssue { path: None, reason: SubmoduleIssueReason::GitmodulesMalformed });
    let issued = views::submodules(&listing);
    assert!(issued.contains("unavailable or incomplete"), "{issued}");
    assert!(issued.contains("Metadata issues: 1"), "{issued}");
    assert!(!issued.contains("No submodules."), "{issued}");

    listing.issues.clear();
    listing.truncation = Some(SubmoduleTruncation::MetadataBudgetExhausted);
    let truncated = views::submodules(&listing);
    assert!(truncated.contains("unavailable or incomplete"), "{truncated}");
    assert!(truncated.contains("Listing truncated."), "{truncated}");
    assert!(!truncated.contains("No submodules."), "{truncated}");
}

#[test]
fn subtree_view_distinguishes_complete_empty_and_truncated_history() {
    let mut listing = SubtreeListing { entries: Vec::new(), complete: true, malformed_count: 0 };
    assert_eq!(views::subtrees(&listing), "Subtrees\nNo subtrees.\n");

    listing.complete = false;
    let incomplete = views::subtrees(&listing);
    assert!(incomplete.contains("Listing incomplete"), "{incomplete}");
    assert!(!incomplete.contains("No subtrees."), "{incomplete}");

    listing.entries.push(SubtreeEntry {
        prefix: "vendor/lib".to_owned(),
        split_commit: None,
        mainline_commit: None,
        remote_hint: None,
        last_sync_commit: "a".repeat(40),
    });
    let partial = views::subtrees(&listing);
    assert!(partial.contains("vendor/lib"), "{partial}");
    assert!(partial.contains("Listing incomplete"), "{partial}");
}

#[test]
fn subtree_view_reports_malformed_metadata_without_claiming_no_subtrees() {
    for complete in [false, true] {
        let listing = SubtreeListing { entries: Vec::new(), complete, malformed_count: 1 };
        let rendered = views::subtrees(&listing);
        assert!(rendered.contains("Listing incomplete"), "{rendered}");
        assert!(rendered.contains("unreadable metadata"), "{rendered}");
        assert!(!rendered.contains("No subtrees."), "{rendered}");
    }
}

#[test]
fn json_is_opt_in_and_piped_human_errors_use_stderr() {
    let cli = Cli::try_parse_from(["gv", "worktree", "list", "--repo", "/repo"]).unwrap();
    assert_eq!(cli.command, Command::Worktree { command: WorktreeCommand::List });
    assert_eq!(cli.global.repo, Some("/repo".into()));
    assert!(!cli.global.json);
    let temporary = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["worktree", "list", "--repo"])
        .arg(temporary.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.starts_with("error: "));
    assert!(!error.contains('\x1b'));
}

const OLD_PATH: &str = "group/old-name";
const NEW_PATH: &str = "group/new-name";
const MINIMUM_RELEASE: &str = "18.0";
const BELOW_RELEASE: &str = "17.9.1";

fn compatibility(
    verdict: ProviderCompatibilityVerdict,
    server_version: Option<&str>,
    unavailable_capabilities: Vec<ProviderCapability>,
) -> ProviderCompatibility {
    ProviderCompatibility {
        verdict,
        minimum_version: MINIMUM_RELEASE.to_owned(),
        server_version: server_version.map(str::to_owned),
        unavailable_capabilities,
    }
}

#[test]
fn compatibility_view_names_the_verdict_server_and_every_unavailable_capability() {
    let unavailable = vec![ProviderCapability::ReviewSummaries, ProviderCapability::CheckRuns];
    let output = views::provider_compatibility(&compatibility(
        ProviderCompatibilityVerdict::BelowMinimum,
        Some(BELOW_RELEASE),
        unavailable.clone(),
    ));
    assert!(!unavailable.is_empty());
    assert!(output.starts_with("below minimum"));
    assert!(output.contains(BELOW_RELEASE));
    assert!(output.contains(MINIMUM_RELEASE));
    for capability in unavailable {
        assert!(output.contains(capability.label()), "{output}");
    }
}

#[test]
fn compatibility_view_distinguishes_compatible_unverified_and_empty_sets() {
    let compatible = views::provider_compatibility(&compatibility(
        ProviderCompatibilityVerdict::Compatible,
        None,
        Vec::new(),
    ));
    let unverified = views::provider_compatibility(&compatibility(
        ProviderCompatibilityVerdict::Unverified,
        None,
        vec![ProviderCapability::NativeStacks],
    ));
    assert!(compatible.starts_with("compatible"));
    assert!(compatible.contains("unavailable: none"));
    assert!(unverified.starts_with("unverified"));
    assert!(unverified.contains(ProviderCapability::NativeStacks.label()));
    assert_ne!(compatible, unverified);
}

#[test]
fn compatibility_view_neutralizes_control_characters_in_the_server_release() {
    let output = views::provider_compatibility(&compatibility(
        ProviderCompatibilityVerdict::Compatible,
        Some("18.1\x1b[2J\n"),
        Vec::new(),
    ));
    assert!(!output.contains('\x1b'));
    assert_eq!(output.matches('\n').count(), 1);
}

#[test]
fn stale_remote_view_names_both_paths_and_neutralizes_control_characters() {
    let output = views::pr_stale_remote_url(&StaleRemoteUrl {
        remote_full_path: format!("{OLD_PATH}\x1b[2J"),
        current_full_path: NEW_PATH.to_owned(),
    });
    assert!(output.contains("remote URL is stale"));
    assert!(output.contains(OLD_PATH));
    assert!(output.contains(NEW_PATH));
    assert!(!output.contains('\x1b'));
}
