const SEPARATOR: u8 = b'/';
const ESCAPE: u8 = b'\\';
const STAR: u8 = b'*';
const ANY: u8 = b'?';
const CLASS_OPEN: u8 = b'[';
const CLASS_CLOSE: u8 = b']';
const CLASS_RANGE: u8 = b'-';
const CLASS_NEGATIONS: [u8; 2] = [b'!', b'^'];
const NAMED_CLASS_OPEN: &[u8] = b"[:";
const NAMED_CLASS_CLOSE: &[u8] = b":]";
const VERTICAL_TAB: u8 = 0x0b;
const WILDCARDS: [u8; 4] = [STAR, ANY, CLASS_OPEN, ESCAPE];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WildOptions {
    pub(crate) path_name: bool,
    pub(crate) fold_case: bool,
}

#[derive(Clone, Copy)]
struct Retry {
    pattern: usize,
    text: usize,
    step: Step,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    WithinName,
    AnyByte,
    WholeDirectory,
}

pub(crate) fn has_wildcard(pattern: &[u8]) -> bool {
    pattern.iter().any(|byte| WILDCARDS.contains(byte))
}

pub(crate) fn same_bytes(left: &[u8], right: &[u8], fold_case: bool) -> bool {
    if fold_case { left.eq_ignore_ascii_case(right) } else { left == right }
}

pub(crate) fn wildmatch(pattern: &[u8], text: &[u8], options: WildOptions) -> bool {
    let (mut at, mut reached) = (0, 0);
    let mut within_name: Option<Retry> = None;
    let mut across: Option<Retry> = None;
    loop {
        if at == pattern.len() && reached == text.len() {
            return true;
        }
        if pattern.get(at) == Some(&STAR) {
            let (step, next) = star(pattern, at, options);
            let retry = Retry { pattern: next, text: reached, step };
            if step == Step::WithinName {
                within_name = Some(retry);
            } else {
                across = Some(retry);
                within_name = None;
            }
            at = next;
            continue;
        }
        if let Some(next) = single(pattern, at, text.get(reached).copied(), options) {
            at = next;
            reached += 1;
            continue;
        }
        let resumed = within_name
            .and_then(|retry| extend(retry, text))
            .map(|retry| (Some(retry), across))
            .or_else(|| {
                across.and_then(|retry| extend(retry, text)).map(|retry| (None, Some(retry)))
            });
        let Some((name, directory)) = resumed else {
            return false;
        };
        (within_name, across) = (name, directory);
        let Some(retry) = within_name.or(across) else {
            return false;
        };
        (at, reached) = (retry.pattern, retry.text);
    }
}

fn star(pattern: &[u8], at: usize, options: WildOptions) -> (Step, usize) {
    let length = pattern[at..].iter().take_while(|byte| **byte == STAR).count();
    let end = at + length;
    if !options.path_name {
        return (Step::AnyByte, end);
    }
    let opens_name = at == 0 || pattern[at - 1] == SEPARATOR;
    if length > 1 && opens_name {
        if end == pattern.len() {
            return (Step::AnyByte, end);
        }
        if pattern[end] == SEPARATOR {
            return (Step::WholeDirectory, end + 1);
        }
    }
    (Step::WithinName, end)
}

fn extend(retry: Retry, text: &[u8]) -> Option<Retry> {
    let rest = text.get(retry.text..)?;
    let consumed = match retry.step {
        Step::WithinName => rest.first().filter(|byte| **byte != SEPARATOR).map(|_| 1),
        Step::AnyByte => rest.first().map(|_| 1),
        Step::WholeDirectory => {
            rest.iter().position(|byte| *byte == SEPARATOR).map(|position| position + 1)
        }
    }?;
    Some(Retry { text: retry.text + consumed, ..retry })
}

fn single(pattern: &[u8], at: usize, byte: Option<u8>, options: WildOptions) -> Option<usize> {
    let byte = byte?;
    let same = |expected: u8| {
        expected == byte || (options.fold_case && expected.eq_ignore_ascii_case(&byte))
    };
    match *pattern.get(at)? {
        ANY => (!options.path_name || byte != SEPARATOR).then_some(at + 1),
        CLASS_OPEN => {
            let (matched, next) = class(&pattern[at + 1..], byte, options.fold_case)?;
            (matched && (!options.path_name || byte != SEPARATOR)).then_some(at + 1 + next)
        }
        ESCAPE => same(*pattern.get(at + 1)?).then_some(at + 2),
        literal => same(literal).then_some(at + 1),
    }
}

fn class(pattern: &[u8], byte: u8, fold_case: bool) -> Option<(bool, usize)> {
    let negated = pattern.first().is_some_and(|first| CLASS_NEGATIONS.contains(first));
    let start = usize::from(negated);
    let mut at = start;
    let mut matched = false;
    loop {
        let current = *pattern.get(at)?;
        if current == CLASS_CLOSE && at > start {
            return Some((matched != negated, at + 1));
        }
        if pattern[at..].starts_with(NAMED_CLASS_OPEN)
            && let Some(length) = pattern[at + NAMED_CLASS_OPEN.len()..]
                .windows(NAMED_CLASS_CLOSE.len())
                .position(|window| window == NAMED_CLASS_CLOSE)
        {
            let name = &pattern[at + NAMED_CLASS_OPEN.len()..][..length];
            matched |= named_class(name, byte, fold_case)?;
            at += NAMED_CLASS_OPEN.len() + length + NAMED_CLASS_CLOSE.len();
            continue;
        }
        let (low, next) = class_byte(pattern, at)?;
        let (high, next) = match pattern.get(next..next + 2) {
            Some([CLASS_RANGE, end]) if *end != CLASS_CLOSE => class_byte(pattern, next + 1)?,
            _ => (low, next),
        };
        let within = |candidate: u8| (low..=high).contains(&candidate);
        matched |= within(byte)
            || (fold_case
                && (within(byte.to_ascii_lowercase()) || within(byte.to_ascii_uppercase())));
        at = next;
    }
}

fn class_byte(pattern: &[u8], at: usize) -> Option<(u8, usize)> {
    match *pattern.get(at)? {
        ESCAPE => Some((*pattern.get(at + 1)?, at + 2)),
        byte => Some((byte, at + 1)),
    }
}

fn named_class(name: &[u8], byte: u8, fold_case: bool) -> Option<bool> {
    Some(match name {
        b"alnum" => byte.is_ascii_alphanumeric(),
        b"alpha" => byte.is_ascii_alphabetic(),
        b"blank" => byte == b' ' || byte == b'\t',
        b"cntrl" => byte.is_ascii_control(),
        b"digit" => byte.is_ascii_digit(),
        b"graph" => byte.is_ascii_graphic(),
        b"lower" => byte.is_ascii_lowercase() || (fold_case && byte.is_ascii_uppercase()),
        b"print" => byte.is_ascii_graphic() || byte == b' ',
        b"punct" => byte.is_ascii_punctuation(),
        b"space" => byte.is_ascii_whitespace() || byte == VERTICAL_TAB,
        b"upper" => byte.is_ascii_uppercase() || (fold_case && byte.is_ascii_lowercase()),
        b"xdigit" => byte.is_ascii_hexdigit(),
        _ => return None,
    })
}
