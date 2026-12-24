use shared_types::{DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin};

pub fn file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks,
        content_unchanged: false,
    }
}

pub fn text_line(origin: DiffLineOrigin, number: u32, text: &str) -> DiffLine {
    DiffLine {
        origin,
        old_lineno: Some(number),
        new_lineno: Some(number),
        content: format!("{text}\n"),
        raw_content: Vec::new(),
    }
}

pub fn numbered_line(origin: DiffLineOrigin, number: u32) -> DiffLine {
    text_line(origin, number, &format!("line {number}"))
}
