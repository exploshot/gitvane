use gitvane_core::issue_references::parse_issue_references;
use gitvane_core::provider_commands::ReferenceUrls;

const CODE_MARK: char = '`';
const FENCE_MARKS: [char; 2] = ['`', '~'];
const FENCE_MIN_RUN: usize = 3;
const INDENTED_CODE_SPACES: usize = 4;
const BLOCK_PREFIX: [char; 6] = [' ', '\t', '>', '-', '*', '+'];
const ESCAPE: char = '\\';
const TEXT_OPEN: char = '[';
const TEXT_CLOSE: char = ']';
const TARGET_OPEN: &str = "](";
const TARGET_CLOSE: char = ')';
const URL_SEPARATOR: char = '/';

struct Fence {
    mark: char,
    run: usize,
}

#[derive(Default)]
struct LinkState {
    text_depth: usize,
    in_target: bool,
    fence: Option<Fence>,
}

pub fn link_references(text: &str, urls: Option<&ReferenceUrls>) -> String {
    let Some(urls) = urls else {
        return text.to_owned();
    };
    let mut linked = String::with_capacity(text.len());
    let mut state = LinkState::default();
    for line in text.split_inclusive('\n') {
        if state.is_code_line(line) {
            linked.push_str(line);
        } else {
            link_line(line, urls, &mut state, &mut linked);
        }
    }
    linked
}

fn fence_of(line: &str) -> Option<Fence> {
    let body = line.trim_start_matches(BLOCK_PREFIX);
    let mark = body.chars().next().filter(|mark| FENCE_MARKS.contains(mark))?;
    let run = body.chars().take_while(|candidate| *candidate == mark).count();
    (run >= FENCE_MIN_RUN).then_some(Fence { mark, run })
}

impl LinkState {
    fn is_code_line(&mut self, line: &str) -> bool {
        let fence = fence_of(line);
        match (&self.fence, fence) {
            (Some(open), Some(candidate))
                if candidate.mark == open.mark
                    && candidate.run >= open.run
                    && line
                        .trim_matches(|c: char| BLOCK_PREFIX.contains(&c) || c == '\n' || c == '\r')
                        .chars()
                        .all(|c| c == open.mark) =>
            {
                self.fence = None;
                true
            }
            (Some(_), _) => true,
            (None, Some(opened)) => {
                self.fence = Some(opened);
                true
            }
            (None, None) => {
                line.starts_with('\t') || line.starts_with(&" ".repeat(INDENTED_CODE_SPACES))
            }
        }
    }

    fn admits(&self, before: &str) -> bool {
        self.text_depth == 0
            && !self.in_target
            && !before.ends_with(ESCAPE)
            && !before.ends_with(URL_SEPARATOR)
    }

    fn scan(&mut self, prose: &str) {
        let mut previous: Option<char> = None;
        for (at, mark) in prose.char_indices() {
            match mark {
                TEXT_OPEN if previous != Some(ESCAPE) => self.text_depth += 1,
                TEXT_CLOSE if previous != Some(ESCAPE) => {
                    self.text_depth = self.text_depth.saturating_sub(1);
                }
                TARGET_CLOSE => self.in_target = false,
                _ => {}
            }
            if prose.get(at..).is_some_and(|rest| rest.starts_with(TARGET_OPEN)) {
                self.in_target = true;
            }
            previous = Some(mark);
        }
    }
}

fn code_mark(text: &str) -> Option<usize> {
    text.match_indices(CODE_MARK).map(|(at, _)| at).find(|at| !text[..*at].ends_with(ESCAPE))
}

fn link_line(line: &str, urls: &ReferenceUrls, state: &mut LinkState, linked: &mut String) {
    let mut rest = line;
    while let Some(open) = code_mark(rest) {
        let Some((prose, code)) = rest.split_at_checked(open) else {
            break;
        };
        link_prose(prose, urls, state, linked);
        let run = code.chars().take_while(|mark| *mark == CODE_MARK).count();
        let Some((marks, after)) = code.split_at_checked(run) else {
            break;
        };
        let Some(close) = after.find(marks) else {
            linked.push_str(code);
            return;
        };
        let Some((span, tail)) = code.split_at_checked(run + close + run) else {
            break;
        };
        linked.push_str(span);
        rest = tail;
    }
    link_prose(rest, urls, state, linked);
}

fn link_prose(prose: &str, urls: &ReferenceUrls, state: &mut LinkState, linked: &mut String) {
    let mut copied = 0;
    let mut scanned = 0;
    for reference in parse_issue_references(prose) {
        let range = reference.range.clone();
        let (Some(number), None) = (reference.provider_number(), reference.repository.as_ref())
        else {
            continue;
        };
        let (Some(skipped), Some(kept), Some(label)) = (
            prose.get(scanned..range.start),
            prose.get(copied..range.start),
            prose.get(range.clone()),
        ) else {
            continue;
        };
        state.scan(skipped);
        scanned = range.start;
        let url = if reference.is_merge_request() {
            urls.merge_request(number)
        } else {
            urls.issue(number)
        };
        let (Ok(url), Some(before)) = (url, prose.get(..range.start)) else {
            continue;
        };
        if !state.admits(before) {
            continue;
        }
        linked.push_str(kept);
        linked.push_str(&format!("[{label}]({url})"));
        copied = range.end;
    }
    if let Some(rest) = prose.get(scanned..) {
        state.scan(rest);
    }
    if let Some(tail) = prose.get(copied..) {
        linked.push_str(tail);
    }
}
