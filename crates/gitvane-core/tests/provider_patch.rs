use gitvane_core::provider_patch::parse_provider_patch;
use shared_types::DiffLineOrigin;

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
fn count_mismatch_is_an_error() {
    let patch = "@@ -1,2 +1,2 @@\n-removed\n+added\n@@ -8,1 +8,1 @@\n-old\n+new";
    assert!(parse_provider_patch(Some(patch)).is_err());
}

#[test]
fn multiple_hunks_parse_in_order() {
    let patch = "@@ -1,1 +1,1 @@\n-a\n+b\n@@ -10,1 +10,1 @@\n-c\n+d\n";
    let hunks = parse_provider_patch(Some(patch)).unwrap();
    let starts: Vec<_> = hunks.iter().map(|hunk| hunk.old_start).collect();
    assert_eq!(starts, vec![1, 10]);
}
