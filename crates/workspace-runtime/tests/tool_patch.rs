use shared_types::agent_tooling::{ToolCallOutput, ToolResult};
use shared_types::{DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin};
use workspace_runtime::tool_patch::{NoPatch, file_patch, without_secrets};

const PATH: &str = "src/lib.rs";

fn changed(status: DiffFileStatus, lines: &[&[u8]]) -> DiffFile {
    let lines: Vec<_> = (1..)
        .zip(lines)
        .map(|(number, content)| DiffLine {
            origin: DiffLineOrigin::Addition,
            old_lineno: None,
            new_lineno: Some(number),
            content: String::from_utf8_lossy(content).into_owned(),
            raw_content: content.to_vec(),
        })
        .collect();
    let hunk = DiffHunk {
        selection: None,
        header: "@@ -0,0 +1 @@\n".to_owned(),
        old_start: 0,
        old_lines: 0,
        new_start: 1,
        new_lines: 1,
        lines,
    };
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some("src/old.rs".to_owned()),
        new_path: Some(PATH.to_owned()),
        status,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: if hunk.lines.is_empty() { Vec::new() } else { vec![hunk] },
        content_unchanged: false,
    }
}

#[test]
fn one_line_that_may_not_be_passed_on_does_not_hide_the_file() {
    let lines: [&[u8]; 6] = [
        b"first\r\n",
        b"api_key = \"abcdef\"\n",
        b"caf\xe9\n",
        b"\x1b[31m\xe2\x80\xaered\n",
        b"\n",
        b"last",
    ];
    let patch = file_patch(PATH, &changed(DiffFileStatus::Modified, &lines)).expect("patch");
    assert!(!patch.complete);
    let shown: Vec<_> = patch.patch.as_str().lines().skip(4).collect();
    assert_eq!(shown.len(), lines.len() + 1, "{shown:?}");
    assert_eq!(shown[0], "+first\\r");
    assert!(!shown[1].contains("abcdef"));
    assert_eq!(shown[2], "+caf\u{fffd}");
    assert_eq!(shown[3], "+\\u{1b}[31m\\u{202e}red");
    assert_eq!(shown[4..], ["+", "+last", "\\ No newline at end of file"]);
}

#[test]
fn a_large_diff_is_cut_with_a_marker_and_still_fits_a_tool_answer() {
    let line = b"\t\"quoted\" \\ text\n".as_slice();
    let file = changed(DiffFileStatus::Modified, &vec![line; 20_000]);
    let patch = file_patch(PATH, &file).expect("patch");
    assert!(!patch.complete);
    let patch = patch.patch;
    assert!(patch.as_str().lines().count() > 1000);
    assert!(patch.as_str().ends_with("with the blob_read tool.]\n"));
    ToolCallOutput::new(ToolResult::CommitDiff { patch }, false).expect("answer");
}

#[test]
fn a_renamed_file_is_shown_and_a_binary_one_is_not() {
    let renamed = file_patch(PATH, &changed(DiffFileStatus::Renamed, &[])).expect("patch");
    assert!(renamed.complete);
    assert!(renamed.patch.as_str().contains("rename from src/old.rs\nrename to src/lib.rs\n"));
    let binary = DiffFile { binary: true, ..changed(DiffFileStatus::Modified, &[b"text\n"]) };
    assert_eq!(file_patch(PATH, &binary), Err(NoPatch::Binary));
    let empty = changed(DiffFileStatus::Modified, &[]);
    assert_eq!(file_patch(PATH, &empty), Err(NoPatch::NoContent));
}

#[test]
fn a_private_key_and_a_file_for_secrets_are_not_passed_on() {
    let label = "PRIVATE KEY-----";
    let block = [
        format!("-----BEGIN {label}\n"),
        "MIIEvQIBADAN\n".to_owned(),
        format!("-----END {label}\n"),
    ];
    let whole: Vec<_> = block.iter().map(String::as_bytes).chain([b"after\n".as_slice()]).collect();
    for (lines, hidden) in [(whole.as_slice(), 3), (&whole[1..], 2)] {
        let patch =
            file_patch(PATH, &changed(DiffFileStatus::Modified, lines)).expect("patch").patch;
        assert!(!patch.as_str().contains("MIIE"), "{}", patch.as_str());
        assert_eq!(patch.as_str().matches("+[redacted]\n").count(), hidden);
        assert!(patch.as_str().ends_with("+after\n"));
    }
    let secrets = changed(DiffFileStatus::Modified, &[b"text\n"]);
    assert_eq!(file_patch("deploy/.env", &secrets), Err(NoPatch::Withheld));
}

#[test]
fn a_key_end_in_code_hides_only_its_own_block() {
    let lines: [&[u8]; 4] = [
        b"fn check(user: &User) {\n",
        b"allow(user);\n",
        b"MIIEvQIBADAN\n",
        b"-----END PRIVATE KEY-----\n",
    ];
    let shown = file_patch(PATH, &changed(DiffFileStatus::Modified, &lines)).expect("patch");
    assert!(!shown.complete);
    let patch = shown.patch.as_str();
    assert!(patch.contains("+fn check(user: &User) {\n+allow(user);\n"), "{patch}");
    assert_eq!(patch.matches("+[redacted]\n").count(), 2);
}

#[test]
fn lines_from_the_middle_of_a_key_are_not_passed_on() {
    let body = format!("{}\n", "Ab3+".repeat(16));
    let middle: Vec<_> = vec![body.as_bytes(); 3];
    let shown = file_patch(PATH, &changed(DiffFileStatus::Modified, &middle)).expect("patch");
    assert!(!shown.complete);
    assert_eq!(shown.patch.as_str().matches("+[redacted]\n").count(), middle.len());

    let digest = format!("{}\n", "ab30".repeat(16));
    let digest = changed(DiffFileStatus::Modified, &[digest.as_bytes()]);
    assert!(file_patch(PATH, &digest).expect("patch").complete);
    let alone = changed(DiffFileStatus::Modified, &middle[..1]);
    assert!(!file_patch(PATH, &alone).expect("patch").complete);
    let mut marked = changed(DiffFileStatus::Modified, &[b"-----BEGIN PRIVATE KEY-----\n"]);
    marked.hunks.extend(alone.hunks);
    let shown = file_patch(PATH, &marked).expect("patch");
    assert!(!shown.patch.as_str().contains("Ab3+"));
}

#[test]
fn a_file_that_is_read_whole_loses_its_secret_lines_only() {
    let text = "first\n-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\nlast\n";
    assert_eq!(without_secrets(text, false), "first\n[redacted]\n[redacted]\n[redacted]\nlast\n");
}
