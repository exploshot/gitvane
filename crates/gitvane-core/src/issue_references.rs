use std::ops::Range;

const MAX_SCAN_BYTES: usize = 16_384;
const MAX_PREFIX_BYTES: usize = 16;
const MAX_NUMBER_DIGITS: usize = 10;
const UNQUALIFIED_WORD: &[u8] = b"issue";
const TRACKER_JOINER: u8 = b'-';
const PATH_SEPARATOR: u8 = b'/';
const ISSUE_MARK: u8 = b'#';
const MERGE_REQUEST_MARK: u8 = b'!';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueReferenceKind {
    Tracker,
    Provider,
    MergeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueReference {
    pub kind: IssueReferenceKind,
    pub issue_id: String,
    pub repository: Option<String>,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ReferenceBinding<'a> {
    pub prefixes: &'a [String],
    pub provider_path: Option<&'a str>,
}

impl IssueReference {
    pub fn is_bound(&self, binding: &ReferenceBinding) -> bool {
        match self.kind {
            IssueReferenceKind::Tracker => {
                self.issue_id.split_once(char::from(TRACKER_JOINER)).is_some_and(|(prefix, _)| {
                    binding.prefixes.iter().any(|bound| bound.eq_ignore_ascii_case(prefix))
                })
            }
            IssueReferenceKind::Provider | IssueReferenceKind::MergeRequest => {
                binding.provider_path.is_some_and(|path| {
                    self.repository.as_deref().is_none_or(|named| named.eq_ignore_ascii_case(path))
                })
            }
        }
    }

    pub fn provider_number(&self) -> Option<u64> {
        match self.kind {
            IssueReferenceKind::Tracker => None,
            IssueReferenceKind::Provider | IssueReferenceKind::MergeRequest => {
                self.issue_id.get(1..)?.parse().ok()
            }
        }
    }

    pub fn is_merge_request(&self) -> bool {
        self.kind == IssueReferenceKind::MergeRequest
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_segment(byte: u8) -> bool {
    is_word(byte) || byte == b'.' || byte == TRACKER_JOINER
}

fn is_mark(byte: u8) -> bool {
    byte == ISSUE_MARK || byte == MERGE_REQUEST_MARK
}

fn word_before(bytes: &[u8], at: usize) -> bool {
    at.checked_sub(1).and_then(|previous| bytes.get(previous)).copied().is_some_and(is_word)
}

fn word_at(bytes: &[u8], at: usize) -> bool {
    bytes.get(at).copied().is_some_and(is_word)
}

fn run_end(bytes: &[u8], from: usize, member: fn(u8) -> bool) -> usize {
    from + bytes.iter().skip(from).take_while(|byte| member(**byte)).count()
}

fn text_of(bytes: &[u8], range: Range<usize>, upper: bool) -> String {
    bytes
        .iter()
        .skip(range.start)
        .take(range.len())
        .map(|byte| char::from(if upper { byte.to_ascii_uppercase() } else { *byte }))
        .collect()
}

struct Scan<'a> {
    scanned: &'a [u8],
    whole: &'a [u8],
    cut_inside_word: bool,
}

impl Scan<'_> {
    fn digits_after(&self, at: usize) -> Option<usize> {
        let end = run_end(self.scanned, at, |byte| byte.is_ascii_digit());
        (end > at && !word_at(self.scanned, end)).then_some(end)
    }

    fn admits(&self, end: usize, digit_count: usize) -> bool {
        let cut_word = end == self.scanned.len() && self.cut_inside_word;
        !cut_word && digit_count <= MAX_NUMBER_DIGITS
    }

    fn tracker(&self) -> Vec<IssueReference> {
        let mut found = Vec::new();
        let mut at = 0;
        while at < self.scanned.len() {
            let word_end = run_end(self.scanned, at, is_word);
            let starts_alphabetic = self.scanned.get(at).is_some_and(u8::is_ascii_alphabetic);
            let joined = self.scanned.get(word_end) == Some(&TRACKER_JOINER);
            let matched = (starts_alphabetic && joined)
                .then(|| self.digits_after(word_end + 1))
                .flatten()
                .map(|end| (word_end + 1..end, end));
            let Some((digits, end)) = matched else {
                at = word_end.max(at + 1);
                continue;
            };
            let prefix = at..word_end;
            let bare_issue_word = self.scanned.get(prefix.clone()) == Some(UNQUALIFIED_WORD)
                && self.whole.get(end) == Some(&TRACKER_JOINER);
            let admitted = prefix.len() <= MAX_PREFIX_BYTES && self.admits(end, digits.len());
            if !bare_issue_word && admitted {
                found.push(IssueReference {
                    kind: IssueReferenceKind::Tracker,
                    issue_id: format!(
                        "{}{}{}",
                        text_of(self.scanned, prefix, true),
                        char::from(TRACKER_JOINER),
                        text_of(self.scanned, digits, false)
                    ),
                    repository: None,
                    range: at..end,
                });
            }
            at = end;
        }
        found
    }

    fn qualified_end(&self, first_end: usize) -> Option<(usize, usize)> {
        let mut end = first_end;
        let mut groups = 0;
        while self.scanned.get(end) == Some(&PATH_SEPARATOR) {
            let segment_end = run_end(self.scanned, end + 1, is_segment);
            if segment_end == end + 1 {
                break;
            }
            end = segment_end;
            groups += 1;
        }
        let marked = self.scanned.get(end).copied().is_some_and(is_mark);
        let digits_end = (groups > 0 && marked).then(|| self.digits_after(end + 1)).flatten()?;
        Some((end, digits_end))
    }

    fn qualified(&self) -> Vec<IssueReference> {
        let mut found = Vec::new();
        let mut at = 0;
        while at < self.scanned.len() {
            let starts_segment = self.scanned.get(at).copied().is_some_and(is_segment);
            if !starts_segment || word_before(self.scanned, at) {
                at += 1;
                continue;
            }
            let first_end = run_end(self.scanned, at, is_segment);
            let Some((mark_at, end)) = self.qualified_end(first_end) else {
                at = first_end;
                continue;
            };
            if self.admits(end, end - mark_at - 1) {
                found.push(self.marked(Some(at..mark_at), at, mark_at, end));
            }
            at = end;
        }
        found
    }

    fn marked(
        &self,
        repository: Option<Range<usize>>,
        start: usize,
        mark_at: usize,
        end: usize,
    ) -> IssueReference {
        let merge_request = self.scanned.get(mark_at) == Some(&MERGE_REQUEST_MARK);
        IssueReference {
            kind: if merge_request {
                IssueReferenceKind::MergeRequest
            } else {
                IssueReferenceKind::Provider
            },
            issue_id: text_of(self.scanned, mark_at..end, false),
            repository: repository.map(|path| text_of(self.scanned, path, false)),
            range: start..end,
        }
    }

    fn numbered(&self) -> Vec<IssueReference> {
        let mut found = Vec::new();
        let mut at = 0;
        while at < self.scanned.len() {
            let marked = self.scanned.get(at).copied().is_some_and(is_mark);
            let end = (marked && !word_before(self.scanned, at))
                .then(|| self.digits_after(at + 1))
                .flatten();
            let Some(end) = end else {
                at += 1;
                continue;
            };
            if self.admits(end, end - at - 1) {
                found.push(self.marked(None, at, at, end));
            }
            at = end;
        }
        found
    }
}

pub fn parse_issue_references(text: &str) -> Vec<IssueReference> {
    let whole = text.as_bytes();
    let (scanned, rest) = whole.split_at(whole.len().min(MAX_SCAN_BYTES));
    let scan = Scan { scanned, whole, cut_inside_word: rest.first().copied().is_some_and(is_word) };
    let mut found = scan.tracker();
    found.extend(scan.qualified());
    found.extend(scan.numbered());
    found.sort_by(|a, b| a.range.start.cmp(&b.range.start).then(b.range.end.cmp(&a.range.end)));
    let mut distinct: Vec<IssueReference> = Vec::new();
    for reference in found {
        if distinct.last().is_none_or(|last| reference.range.start >= last.range.end) {
            distinct.push(reference);
        }
    }
    distinct
}
