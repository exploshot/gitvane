pub(crate) const MAX_ERROR_CHARS: usize = 4096;

pub(crate) fn bounded_failure_detail(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = stdout.trim();
    let stderr = stderr.trim();
    let reserved_stdout = stdout.chars().count().min(MAX_ERROR_CHARS / 2);
    let separator_chars = usize::from(!stdout.is_empty() && !stderr.is_empty());
    let stderr_budget = MAX_ERROR_CHARS - reserved_stdout - separator_chars;
    let mut detail: String = stderr.chars().take(stderr_budget).collect();
    if !stdout.is_empty() {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.extend(stdout.chars().take(MAX_ERROR_CHARS - detail.chars().count()));
    }
    detail
}
