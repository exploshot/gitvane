use shared_types::agent_tooling::{MAX_TOOL_PATCH_BYTES, ToolPatch};
use shared_types::{DiffFile, DiffFileStatus, DiffLineOrigin};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPatch {
    Binary,
    Renamed,
    Copied,
    NoContent,
    NotText,
    NoFinalNewline,
    TooLarge,
    Withheld,
}

impl NoPatch {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Binary => "it is a binary file",
            Self::Renamed => "it was renamed",
            Self::Copied => "it was copied",
            Self::NoContent => "no line changed",
            Self::NotText => "it is not UTF-8 text",
            Self::NoFinalNewline => "a line has no newline at the end",
            Self::TooLarge => "the diff is too large",
            Self::Withheld => "the diff has text that may not be passed on",
        }
    }
}

fn add_patch_text(patch: &mut String, text: &str) -> Result<(), NoPatch> {
    if text.len() > MAX_TOOL_PATCH_BYTES.saturating_sub(patch.len()) {
        return Err(NoPatch::TooLarge);
    }
    patch.push_str(text);
    Ok(())
}

pub fn file_patch(path: &str, file: &DiffFile) -> Result<ToolPatch, NoPatch> {
    match file.status {
        DiffFileStatus::Renamed => return Err(NoPatch::Renamed),
        DiffFileStatus::Copied => return Err(NoPatch::Copied),
        _ if file.binary => return Err(NoPatch::Binary),
        _ if file.hunks.is_empty() => return Err(NoPatch::NoContent),
        _ => {}
    }
    let mut patch = String::new();
    add_patch_text(&mut patch, &format!("diff --git a/{path} b/{path}\n"))?;
    let old_header = if file.status == DiffFileStatus::Added {
        "--- /dev/null\n".to_owned()
    } else {
        format!("--- a/{path}\n")
    };
    let new_header = if file.status == DiffFileStatus::Deleted {
        "+++ /dev/null\n".to_owned()
    } else {
        format!("+++ b/{path}\n")
    };
    add_patch_text(&mut patch, &old_header)?;
    add_patch_text(&mut patch, &new_header)?;
    for hunk in &file.hunks {
        add_patch_text(&mut patch, &hunk.header)?;
        for line in &hunk.lines {
            let raw = std::str::from_utf8(&line.raw_content).map_err(|_| NoPatch::NotText)?;
            if !raw.ends_with('\n') {
                return Err(NoPatch::NoFinalNewline);
            }
            let prefix = match line.origin {
                DiffLineOrigin::Context => " ",
                DiffLineOrigin::Addition => "+",
                DiffLineOrigin::Deletion => "-",
            };
            add_patch_text(&mut patch, prefix)?;
            add_patch_text(&mut patch, raw)?;
        }
    }
    ToolPatch::new(patch).map_err(|_| NoPatch::Withheld)
}
