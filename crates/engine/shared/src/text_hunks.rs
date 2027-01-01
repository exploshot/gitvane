use std::time::{Duration, Instant};

use shared_errors::Error;
use shared_types::{DiffHunk, DiffLine, DiffLineOrigin};
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline, group_diff_ops};

const CONTEXT_LINES: usize = 3;
const BINARY_PROBE_BYTES: usize = 8_000;
const SECTION_BYTES: usize = 80;
const COMPARE_TIME: Duration = Duration::from_secs(1);

pub fn text_hunks(
    old: &[u8],
    new: &[u8],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<Vec<DiffHunk>>, Error> {
    if [old, new].into_iter().any(|side| side.iter().take(BINARY_PROBE_BYTES).any(|b| *b == 0)) {
        return Ok(None);
    }
    let old: Vec<&[u8]> = old.split_inclusive(|byte| *byte == b'\n').collect();
    let new: Vec<&[u8]> = new.split_inclusive(|byte| *byte == b'\n').collect();
    let deadline = Instant::now().checked_add(COMPARE_TIME);
    let changes = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, deadline);
    let mut hunks = Vec::new();
    let (mut searched, mut section) = (0, String::new());
    for group in group_diff_ops(changes, CONTEXT_LINES) {
        let Some(first) = group.first() else { continue };
        let (old_first, new_first) = (first.old_range().start, first.new_range().start);
        let (mut old_lines, mut new_lines) = (0, 0);
        let mut lines = Vec::new();
        for change in &group {
            let (tag, removed, added) = change.as_tag_tuple();
            old_lines += removed.len();
            new_lines += added.len();
            if tag == DiffTag::Equal {
                for (before, after) in removed.zip(added) {
                    checkpoint()?;
                    lines.push(line(
                        DiffLineOrigin::Context,
                        Some(before),
                        Some(after),
                        new[after],
                    ));
                }
                continue;
            }
            for before in removed {
                checkpoint()?;
                lines.push(line(DiffLineOrigin::Deletion, Some(before), None, old[before]));
            }
            for after in added {
                checkpoint()?;
                lines.push(line(DiffLineOrigin::Addition, None, Some(after), new[after]));
            }
        }
        if let Some(found) = old[searched..old_first].iter().rev().find_map(|line| section_of(line))
        {
            section = found;
        }
        searched = old_first;
        let (old_start, old_range) = range(old_first, old_lines);
        let (new_start, new_range) = range(new_first, new_lines);
        hunks.push(DiffHunk {
            selection: None,
            header: format!("@@ -{old_range} +{new_range} @@{section}\n"),
            old_start,
            old_lines: old_lines as u32,
            new_start,
            new_lines: new_lines as u32,
            lines,
        });
    }
    Ok(Some(hunks))
}

fn line(
    origin: DiffLineOrigin,
    before: Option<usize>,
    after: Option<usize>,
    content: &[u8],
) -> DiffLine {
    DiffLine {
        origin,
        old_lineno: before.map(|index| index as u32 + 1),
        new_lineno: after.map(|index| index as u32 + 1),
        content: String::from_utf8_lossy(content).into_owned(),
        raw_content: content.to_vec(),
    }
}

fn range(first: usize, count: usize) -> (u32, String) {
    let start = first as u32 + u32::from(count > 0);
    (start, if count == 1 { start.to_string() } else { format!("{start},{count}") })
}

fn section_of(line: &[u8]) -> Option<String> {
    line.first().filter(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$'))?;
    let text = line.trim_ascii_end();
    let text = &text[..text.len().min(SECTION_BYTES)];
    text.utf8_chunks().next().map(|chunk| format!(" {}", chunk.valid()))
}
