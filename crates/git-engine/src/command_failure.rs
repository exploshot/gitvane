const UNABLE_TO_ACCESS: &str = "unable to access '";
const ACCESS_REFUSED_SUFFIX: &str = "': Operation not permitted";
pub(crate) const MAX_ERROR_CHARS: usize = 4096;

const ESCAPE: char = '\u{1b}';
const CSI_INTRODUCER: char = '[';
const OSC_INTRODUCER: char = ']';
const BELL: char = '\u{7}';
const STRING_TERMINATOR: char = '\\';
const CSI_FINAL_BYTES: std::ops::RangeInclusive<char> = '@'..='~';
const HOOK_OUTPUT_LIMIT_BYTES: u64 = 2048;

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
            && !shared_types::text_safety::is_invisible_format(character)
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

pub(crate) fn bounded_hook_output(mut output: &std::fs::File) -> std::io::Result<String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    const HALF: u64 = HOOK_OUTPUT_LIMIT_BYTES / 2;
    let length = output.seek(SeekFrom::End(0))?;
    output.rewind()?;
    let mut captured = Vec::new();
    output.take(HALF).read_to_end(&mut captured)?;
    if length > HOOK_OUTPUT_LIMIT_BYTES {
        captured.push(b'\n');
        output.seek(SeekFrom::Start(length - HALF))?;
    }
    output.take(HALF).read_to_end(&mut captured)?;
    Ok(printable(&String::from_utf8_lossy(&captured)).trim().to_owned())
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

pub(crate) fn bounded_failure_detail(stdout: &[u8], stderr: &[u8], budget: usize) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = stdout.trim();
    let stderr = stderr.trim();
    let reserved_stdout = stdout.chars().count().min(budget / 2);
    let separator_chars = usize::from(!stdout.is_empty() && !stderr.is_empty());
    let stderr_budget = budget - reserved_stdout - separator_chars;
    let mut detail = bounded_text(stderr, stderr_budget);
    if !stdout.is_empty() {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str(&bounded_text(stdout, budget - detail.chars().count()));
    }
    detail
}
