pub(crate) const MAX_ERROR_CHARS: usize = 4096;

pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .filter(|character| matches!(character, '\n' | '\t') || !character.is_control())
        .collect()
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
