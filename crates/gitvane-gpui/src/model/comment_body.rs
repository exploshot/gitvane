use shared_types::DiffSide;

const FENCE_MARK: char = '`';
const FENCE_MIN_LENGTH: usize = 3;
const SUGGESTION_INFO: &str = "suggestion";
const HUNK_PREFIX: &str = "@@";
const OLD_RANGE_MARK: char = '-';
const NEW_RANGE_MARK: char = '+';
const RANGE_SEPARATOR: char = ',';
const ADDED_MARK: char = '+';
const REMOVED_MARK: char = '-';
const CONTEXT_MARK: char = ' ';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodySegment {
    Markdown(String),
    Suggestion(Vec<String>),
}

fn fence_length(line: &str) -> usize {
    line.chars().take_while(|mark| *mark == FENCE_MARK).count()
}

fn opening_fence(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    let length = fence_length(trimmed);
    let info = trimmed.get(length..)?;
    (length >= FENCE_MIN_LENGTH && info.trim() == SUGGESTION_INFO).then_some(length)
}

fn closes_fence(line: &str, opened: usize) -> bool {
    let trimmed = line.trim();
    let length = fence_length(trimmed);
    length >= opened && length == trimmed.len()
}

fn closing_index(lines: &[&str], from: usize, opened: usize) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, line)| closes_fence(line, opened))
        .map(|(index, _)| index)
}

fn flush_prose(segments: &mut Vec<BodySegment>, prose: &mut Vec<&str>) {
    if prose.iter().any(|line| !line.trim().is_empty()) {
        segments.push(BodySegment::Markdown(prose.join("\n")));
    }
    prose.clear();
}

pub fn body_segments(body: &str) -> Vec<BodySegment> {
    let lines: Vec<&str> = body.lines().collect();
    let mut segments = Vec::new();
    let mut prose: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let closing =
            opening_fence(lines[index]).and_then(|opened| closing_index(&lines, index + 1, opened));
        match closing {
            Some(end) => {
                flush_prose(&mut segments, &mut prose);
                segments.push(BodySegment::Suggestion(
                    lines[index + 1..end].iter().map(|line| (*line).to_owned()).collect(),
                ));
                index = end + 1;
            }
            None => {
                prose.push(lines[index]);
                index += 1;
            }
        }
    }
    flush_prose(&mut segments, &mut prose);
    segments
}

fn range_start(token: &str, mark: char) -> Option<u64> {
    token.strip_prefix(mark)?.split(RANGE_SEPARATOR).next()?.parse().ok()
}

fn hunk_origin(header: &str) -> Option<(u64, u64)> {
    let mut parts = header.strip_prefix(HUNK_PREFIX)?.split_whitespace();
    let old = range_start(parts.next()?, OLD_RANGE_MARK)?;
    let new = range_start(parts.next()?, NEW_RANGE_MARK)?;
    Some((old, new))
}

pub fn anchored_lines(
    hunk: &str,
    start_line: Option<u64>,
    line: u64,
    side: Option<DiffSide>,
) -> Vec<String> {
    let first = match start_line {
        Some(start) => start,
        None => line,
    };
    let range = first..=line;
    let on_new_side = !matches!(side, Some(DiffSide::Old));
    let mut old = 0;
    let mut new = 0;
    let mut lines = Vec::new();
    for raw in hunk.lines() {
        if let Some((old_origin, new_origin)) = hunk_origin(raw) {
            old = old_origin;
            new = new_origin;
            continue;
        }
        let mut chars = raw.chars();
        let (counts_old, counts_new) = match chars.next() {
            Some(ADDED_MARK) => (false, true),
            Some(REMOVED_MARK) => (true, false),
            Some(CONTEXT_MARK) => (true, true),
            _ => continue,
        };
        let number =
            if on_new_side { counts_new.then_some(new) } else { counts_old.then_some(old) };
        if counts_old {
            old += 1;
        }
        if counts_new {
            new += 1;
        }
        if number.is_some_and(|number| range.contains(&number)) {
            lines.push(chars.as_str().to_owned());
        }
    }
    lines
}
