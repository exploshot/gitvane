const TAIL_MAX_LINES: usize = 4;
const TAIL_MAX_BYTES: usize = 512;
const REDACTED: &str = "<redacted>";
const URL_MARKER: &str = "://";
const ACCOUNT_MARKER: char = '@';
const TOKEN_MIN_LEN: usize = 24;
const TOKEN_EXTRA: [char; 4] = ['-', '_', '+', '='];
const WORD_TRIM: [char; 5] = ['.', ',', ';', '"', '\''];
const LINE_SEPARATOR: &str = " | ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StderrTail(String);

impl StderrTail {
    pub fn from_stderr(stderr: &[u8]) -> Self {
        let text = String::from_utf8_lossy(stderr);
        let lines: Vec<String> = text
            .lines()
            .map(|line| {
                line.chars()
                    .filter(|c| !c.is_control())
                    .collect::<String>()
                    .split_whitespace()
                    .map(redact_word)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|line| !line.is_empty())
            .collect();
        let start = lines.len().saturating_sub(TAIL_MAX_LINES);
        let joined = lines[start..].join(LINE_SEPARATOR);
        let skip = joined.len().saturating_sub(TAIL_MAX_BYTES);
        let start = joined.char_indices().map(|(index, _)| index).find(|index| *index >= skip);
        Self(start.map_or_else(String::new, |index| joined[index..].to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for StderrTail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn redact_word(word: &str) -> &str {
    let trimmed = word.trim_matches(&WORD_TRIM[..]);
    let token = trimmed.len() >= TOKEN_MIN_LEN
        && trimmed.chars().all(|c| c.is_alphanumeric() || TOKEN_EXTRA.contains(&c));
    let url_credentials = trimmed.contains(URL_MARKER) && trimmed.contains(ACCOUNT_MARKER);
    if token || url_credentials { REDACTED } else { word }
}
