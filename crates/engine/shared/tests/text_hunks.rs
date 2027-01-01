use engine_shared::text_hunks;
use shared_errors::Error;
use shared_types::{DiffHunk, DiffLineOrigin};

fn hunks(old: &str, new: &str) -> Vec<DiffHunk> {
    text_hunks(old.as_bytes(), new.as_bytes(), &|| Ok(())).unwrap().unwrap()
}

fn patch(hunks: &[DiffHunk]) -> String {
    let mut patch = String::new();
    for hunk in hunks {
        patch.push_str(&hunk.header);
        for line in &hunk.lines {
            patch.push(match line.origin {
                DiffLineOrigin::Context => ' ',
                DiffLineOrigin::Addition => '+',
                DiffLineOrigin::Deletion => '-',
            });
            patch.push_str(&line.content);
        }
    }
    patch
}

#[test]
fn distant_changes_become_hunks_with_their_section() {
    let old = "fn one() {\n 1\n 2\n 3\n 4\n 5\n 6\n 7\n 8\n 9\n 10\n}\n";
    let new = old.replace(" 1\n", " one\n").replace(" 10\n", "");
    let found = hunks(old, &new);

    let expected = "@@ -1,5 +1,5 @@\n fn one() {\n- 1\n+ one\n  2\n  3\n  4\n\
                    @@ -8,5 +8,4 @@ fn one() {\n  7\n  8\n  9\n- 10\n }\n";
    assert_eq!(patch(&found), expected);
    assert_eq!((found[1].old_start, found[1].old_lines), (8, 5));
    assert_eq!((found[1].new_start, found[1].new_lines), (8, 4));
    let removed = &found[1].lines[3];
    assert_eq!((removed.old_lineno, removed.new_lineno), (Some(11), None));
}

#[test]
fn added_removed_equal_and_binary_files_are_told_apart() {
    assert_eq!(patch(&hunks("", "a\nb")), "@@ -0,0 +1,2 @@\n+a\n+b");
    assert_eq!(patch(&hunks("a\n", "")), "@@ -1 +0,0 @@\n-a\n");
    assert_eq!(patch(&hunks("a", "a\n")), "@@ -1 +1 @@\n-a+a\n");
    assert!(hunks("a\n", "a\n").is_empty());
    assert!(text_hunks(b"a\0", b"a", &|| Ok(())).unwrap().is_none());
}

#[test]
fn a_stop_ends_the_comparison() {
    let stopped = text_hunks(b"a\n", b"b\n", &|| Err(Error::JujutsuRepository));
    assert!(matches!(stopped, Err(Error::JujutsuRepository)));
}
