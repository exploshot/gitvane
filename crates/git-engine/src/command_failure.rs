const UNABLE_TO_ACCESS: &str = "unable to access '";
const ACCESS_REFUSED_SUFFIX: &str = "': Operation not permitted";
pub(crate) const MAX_ERROR_CHARS: usize = 4096;

const ESCAPE: char = '\u{1b}';
const CSI_INTRODUCER: char = '[';
const OSC_INTRODUCER: char = ']';
const BELL: char = '\u{7}';
const STRING_TERMINATOR: char = '\\';
const CSI_FINAL_BYTES: std::ops::RangeInclusive<char> = '@'..='~';
const INVISIBLE_FORMATTING: [std::ops::RangeInclusive<char>; 3] =
    ['\u{200b}'..='\u{200f}', '\u{202a}'..='\u{202e}', '\u{2060}'..='\u{2069}'];
const BYTE_ORDER_MARK: char = '\u{feff}';
pub(crate) const HOOK_OUTPUT_LIMIT_BYTES: u64 = 2048;

pub(crate) fn classify_git_failure(
    stderr: &str,
    otherwise: shared_errors::Error,
) -> shared_errors::Error {
    let refused_path = stderr
        .split_once(UNABLE_TO_ACCESS)
        .and_then(|(_, rest)| rest.split_once(ACCESS_REFUSED_SUFFIX))
        .map(|(path, _)| path)
        .filter(|path| !path.is_empty());
    match refused_path {
        Some(path) => shared_errors::Error::GitConfigurationUnreadable {
            path: std::path::PathBuf::from(path),
        },
        None => otherwise,
    }
}

pub(crate) fn printable(text: &str) -> String {
    let mut characters = text.chars();
    let mut kept = String::with_capacity(text.len());
    while let Some(character) = characters.next() {
        if character == ESCAPE {
            skip_escape_sequence(&mut characters);
        } else if (matches!(character, '\n' | '\t') || !character.is_control())
            && character != BYTE_ORDER_MARK
            && !INVISIBLE_FORMATTING.iter().any(|range| range.contains(&character))
        {
            kept.push(character);
        }
    }
    kept
}

fn skip_escape_sequence(characters: &mut std::str::Chars<'_>) {
    match characters.clone().next() {
        Some(CSI_INTRODUCER) => {
            characters.next();
            for character in characters.by_ref() {
                if CSI_FINAL_BYTES.contains(&character) {
                    break;
                }
            }
        }
        Some(OSC_INTRODUCER) => {
            characters.next();
            let mut previous = None;
            for character in characters.by_ref() {
                if character == BELL || (previous == Some(ESCAPE) && character == STRING_TERMINATOR)
                {
                    break;
                }
                previous = Some(character);
            }
        }
        _ => {}
    }
}

pub(crate) fn bounded_hook_output(mut stream: impl std::io::Read) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut captured = Vec::new();
    (&mut stream).take(HOOK_OUTPUT_LIMIT_BYTES).read_to_end(&mut captured)?;
    let mut text = printable(&String::from_utf8_lossy(&captured)).trim().to_owned();
    let mut end = text.len().min(HOOK_OUTPUT_LIMIT_BYTES as usize);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    Ok(text)
}

pub(crate) fn full_failure_detail(stdout: &[u8], stderr: &[u8]) -> String {
    let mut detail = String::from_utf8_lossy(stderr).into_owned();
    if !stdout.is_empty() {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str(&String::from_utf8_lossy(stdout));
    }
    detail
}

fn bounded_text(text: &str, budget: usize) -> String {
    let length = text.chars().count();
    if length <= budget {
        return text.to_owned();
    }
    if budget == 0 {
        return String::new();
    }
    let first = (budget - 1) / 2;
    let last = budget - 1 - first;
    let mut result: String = text.chars().take(first).collect();
    result.push('\n');
    result.extend(text.chars().rev().take(last).collect::<String>().chars().rev());
    result
}

pub(crate) fn bounded_failure_detail(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = stdout.trim();
    let stderr = stderr.trim();
    let reserved_stdout = stdout.chars().count().min(MAX_ERROR_CHARS / 2);
    let separator_chars = usize::from(!stdout.is_empty() && !stderr.is_empty());
    let stderr_budget = MAX_ERROR_CHARS - reserved_stdout - separator_chars;
    let mut detail = bounded_text(stderr, stderr_budget);
    if !stdout.is_empty() {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str(&bounded_text(stdout, MAX_ERROR_CHARS - detail.chars().count()));
    }
    detail
}
