use gitvane_core::provider_patch::parse_provider_patch;
use shared_types::DiffLineOrigin;

#[test]
fn absent_or_empty_patch_has_no_hunks() {
    assert!(parse_provider_patch(None).unwrap().is_empty());
    assert!(parse_provider_patch(Some("")).unwrap().is_empty());
}

#[test]
fn classifies_lines_with_numbers() {
    let patch = "@@ -8,3 +8,3 @@ fn example()\n before\n-removed\n+added\n after\n";
    let hunks = parse_provider_patch(Some(patch)).unwrap();
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].header, "@@ -8,3 +8,3 @@ fn example()");
    assert_eq!((hunks[0].old_start, hunks[0].new_start), (8, 8));
    assert!(hunks[0].selection.is_none());
    let rows: Vec<_> = hunks[0]
        .lines
        .iter()
        .map(|line| (line.origin, line.old_lineno, line.new_lineno, line.content.as_str()))
        .collect();
    assert_eq!(
        rows,
        vec![
            (DiffLineOrigin::Context, Some(8), Some(8), "before\n"),
            (DiffLineOrigin::Deletion, Some(9), None, "removed\n"),
            (DiffLineOrigin::Addition, None, Some(9), "added\n"),
            (DiffLineOrigin::Context, Some(10), Some(10), "after\n"),
        ]
    );
}

#[test]
fn unknown_prefix_is_an_error() {
    let patch = "@@ -1,2 +1,2 @@\n?malformed\n real\n@@ -8,1 +8,1 @@\n context";
    assert!(parse_provider_patch(Some(patch)).is_err());
}

#[test]
fn count_mismatch_is_an_error() {
    let patch = "@@ -1,2 +1,2 @@\n-removed\n+added\n@@ -8,1 +8,1 @@\n-old\n+new";
    assert!(parse_provider_patch(Some(patch)).is_err());
}

#[test]
fn zero_or_out_of_range_numbers_are_errors() {
    assert!(parse_provider_patch(Some("@@ -0,0 +0,1 @@\n+x")).is_err());
    assert!(parse_provider_patch(Some("@@ -0,1 +1,0 @@\n-x")).is_err());
    assert!(parse_provider_patch(Some("@@ -1,0 +4294967295,2 @@\n+x\n+y")).is_err());
    assert!(parse_provider_patch(Some("@@ -99999999999,1 +1,1 @@\n-a\n+b\n")).is_err());
}

#[test]
fn malformed_no_newline_markers_are_errors() {
    let forged = "@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file forged\n";
    assert!(parse_provider_patch(Some(forged)).is_err());
    let leading = "@@ -1,0 +1,1 @@\n\\ No newline at end of file\n+new\n";
    assert!(parse_provider_patch(Some(leading)).is_err());
}

#[test]
fn omitted_counts_default_to_one() {
    let hunks = parse_provider_patch(Some("@@ -8 +8 @@\n-removed\n+added\n")).unwrap();
    assert_eq!(hunks.len(), 1);
    assert_eq!(
        (hunks[0].old_start, hunks[0].old_lines, hunks[0].new_start, hunks[0].new_lines),
        (8, 1, 8, 1)
    );
}

#[test]
fn no_newline_marker_strips_the_trailing_break() {
    let patch = "@@ -1,1 +1,1 @@\n-old\n+new\n\\ No newline at end of file\n";
    let hunks = parse_provider_patch(Some(patch)).unwrap();
    let last = hunks[0].lines.last().unwrap();
    assert_eq!(last.content, "new");
    assert_eq!(last.raw_content, b"new".to_vec());
}

#[test]
fn multiple_hunks_parse_in_order() {
    let patch = "@@ -1,1 +1,1 @@\n-a\n+b\n@@ -10,1 +10,1 @@\n-c\n+d\n";
    let hunks = parse_provider_patch(Some(patch)).unwrap();
    let starts: Vec<_> = hunks.iter().map(|hunk| hunk.old_start).collect();
    assert_eq!(starts, vec![1, 10]);
}

#[test]
fn only_file_header_rows_may_precede_the_first_hunk() {
    let legal = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n-a\n+b\n";
    assert_eq!(parse_provider_patch(Some(legal)).unwrap().len(), 1);
    assert!(parse_provider_patch(Some("not a hunk header\n@@ -1,1 +1,1 @@\n-a\n+b\n")).is_err());
    assert!(parse_provider_patch(Some("no hunk at all")).is_err());
    assert!(parse_provider_patch(Some("Binary files a/x and b/x differ\n")).unwrap().is_empty());
    assert!(parse_provider_patch(Some("old mode 100644\nnew mode 100755\n")).unwrap().is_empty());
}

#[test]
fn interior_empty_row_is_an_error() {
    assert!(parse_provider_patch(Some("@@ -1,2 +1,2 @@\n a\n\n b\n")).is_err());
}
