use shared_types::agent_tooling::{
    MAX_TOOL_PATCH_BYTES, TOOL_TEXT_REDACTION, ToolPatch, redact_tool_text_credentials,
};
use shared_types::text_safety::is_bidi_control;
use shared_types::{DiffFile, DiffFileStatus, DiffHunk, DiffLineOrigin};

pub use crate::code_index::secrets::is_secret_path;
use crate::code_index::secrets::{holds_key_marker, secret_hunk_lines};

const MAX_LINE_CHARACTERS: usize = 8192;
const LINE_CUT: &str = "[the line goes on]";
const PATCH_CUT: &str =
    "[The diff is longer than this. Read the rest of the file with the blob_read tool.]";
const NO_FINAL_NEWLINE: &str = "\\ No newline at end of file";
const NO_FILE: &str = "/dev/null";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPatch {
    Binary,
    NoContent,
    Withheld,
}

impl NoPatch {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Binary => "it is a binary file",
            Self::NoContent => "no line changed",
            Self::Withheld => "it is a file for secrets or its text may not be passed on",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub patch: ToolPatch,
    pub complete: bool,
}

pub fn without_secrets(text: &str, key_in_file: bool) -> String {
    let lines: Vec<_> = text.split('\n').collect();
    let key_in_file = key_in_file || lines.iter().any(|line| holds_key_marker(line));
    let secret = secret_hunk_lines(&lines, key_in_file);
    let shown: Vec<_> = lines
        .into_iter()
        .zip(secret)
        .map(|(line, secret)| {
            if secret { TOOL_TEXT_REDACTION.to_owned() } else { redact_tool_text_credentials(line) }
        })
        .collect();
    shown.join("\n")
}

fn shown_line(line: &str) -> (String, bool) {
    let mut text = String::new();
    let mut characters = line.chars();
    for character in characters.by_ref().take(MAX_LINE_CHARACTERS) {
        match character {
            '\r' => text.push_str("\\r"),
            '\t' => text.push('\t'),
            hidden if hidden.is_control() || is_bidi_control(hidden) => {
                text.extend(hidden.escape_unicode());
            }
            plain => text.push(plain),
        }
    }
    let cut = characters.next().is_some();
    if cut {
        text.push_str(LINE_CUT);
    }
    let redacted = redact_tool_text_credentials(&text);
    if redacted.trim().is_empty() || ToolPatch::new(redacted.clone()).is_ok() {
        let whole = !cut && redacted == text;
        return (redacted, whole);
    }
    let mut hidden: String = redacted.chars().take(1).collect();
    hidden.push_str(TOOL_TEXT_REDACTION);
    (hidden, false)
}

fn encoded_size(line: &str) -> usize {
    let escaped = line.bytes().filter(|byte| matches!(byte, b'"' | b'\\' | b'\t')).count();
    line.len() + escaped + "\\n".len()
}

struct PatchText {
    text: String,
    room: usize,
    complete: bool,
}

impl PatchText {
    fn add(&mut self, line: &str) -> bool {
        let (line, whole) = shown_line(line);
        self.complete &= whole;
        let Some(room) = self.room.checked_sub(encoded_size(&line)) else {
            return false;
        };
        self.room = room;
        self.text.push_str(&line);
        self.text.push('\n');
        true
    }
}

fn header_lines(path: &str, file: &DiffFile) -> Vec<String> {
    let old = file.old_path.as_deref().filter(|_| file.status != DiffFileStatus::Added);
    let new = Some(path).filter(|_| file.status != DiffFileStatus::Deleted);
    let named = |side: &str, path: Option<&str>| match path {
        Some(path) => format!("{side}/{path}"),
        None => NO_FILE.to_owned(),
    };
    let mut lines = vec![format!("diff --git a/{path} b/{path}")];
    let moved = match file.status {
        DiffFileStatus::Renamed => Some("rename"),
        DiffFileStatus::Copied => Some("copy"),
        _ => None,
    };
    if let Some((moved, old)) = moved.zip(old) {
        lines.push(format!("{moved} from {old}"));
        lines.push(format!("{moved} to {path}"));
    }
    if !file.hunks.is_empty() {
        lines.push(format!("--- {}", named("a", old)));
        lines.push(format!("+++ {}", named("b", new)));
    }
    lines
}

fn add_hunk(patch: &mut PatchText, hunk: &DiffHunk, key_in_file: bool) -> bool {
    let raw: Vec<_> =
        hunk.lines.iter().map(|line| String::from_utf8_lossy(&line.raw_content)).collect();
    let contents: Vec<_> = raw.iter().map(|line| line.trim_end_matches('\n')).collect();
    patch.add(hunk.header.trim_end_matches(['\r', '\n']))
        && hunk.lines.iter().zip(&raw).zip(secret_hunk_lines(&contents, key_in_file)).all(
            |((line, raw), secret)| {
                let prefix = match line.origin {
                    DiffLineOrigin::Context => ' ',
                    DiffLineOrigin::Addition => '+',
                    DiffLineOrigin::Deletion => '-',
                };
                let (content, ended) = match raw.strip_suffix('\n') {
                    Some(content) => (content, true),
                    None => (&**raw, false),
                };
                patch.complete &= !secret;
                let content = if secret { TOOL_TEXT_REDACTION } else { content };
                patch.add(&format!("{prefix}{content}")) && (ended || patch.add(NO_FINAL_NEWLINE))
            },
        )
}

pub fn file_patch(path: &str, file: &DiffFile) -> Result<FilePatch, NoPatch> {
    let moved = matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied);
    if file.binary {
        return Err(NoPatch::Binary);
    }
    if [Some(path), file.old_path.as_deref()].into_iter().flatten().any(is_secret_path) {
        return Err(NoPatch::Withheld);
    }
    if file.hunks.is_empty() && !moved {
        return Err(NoPatch::NoContent);
    }
    let marker = encoded_size(PATCH_CUT);
    let mut patch =
        PatchText { text: String::new(), room: MAX_TOOL_PATCH_BYTES - marker, complete: true };
    let key_in_file = file
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .any(|line| holds_key_marker(&String::from_utf8_lossy(&line.raw_content)));
    let fits = header_lines(path, file).iter().all(|line| patch.add(line))
        && file.hunks.iter().all(|hunk| add_hunk(&mut patch, hunk, key_in_file));
    if !fits {
        patch.complete = false;
        patch.room += marker;
        patch.add(PATCH_CUT);
    }
    let complete = patch.complete;
    ToolPatch::new(patch.text)
        .map(|patch| FilePatch { patch, complete })
        .map_err(|_| NoPatch::Withheld)
}
