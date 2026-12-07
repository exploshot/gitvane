const TAIL_MAX_LINES: usize = 4;
const TAIL_MAX_BYTES: usize = 512;
const REDACTED: &str = "<redacted>";
const REMOTE_PREFIX: &str = "remote:";
const BOILERPLATE: [&str; 5] = [
    "could not read from remote repository",
    "please make sure you have the correct access rights",
    "and the repository exists",
    "the remote end hung up unexpectedly",
    "failed to push some refs",
];
const URL_MARKER: &str = "://";
const ACCOUNT_MARKER: char = '@';
const LABEL_MARKER: char = ':';
const HOST_MARKER: char = '.';
const PATH_SEPARATOR: char = '/';
const HOME_VARIABLE: &str = "HOME";
const HOME_ALIAS: &str = "~";
const WORD_TRIM: [char; 5] = ['.', ',', ';', '"', '\''];
const TOKEN_MIN_LEN: usize = 24;
const TOKEN_EXTRA: [char; 4] = ['-', '_', '+', '='];
const LINE_SEPARATOR: &str = " | ";
const FORMAT_CHARACTER_RANGES: [(u32, u32); 14] = [
    (0xAD, 0xAD),
    (0x600, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70F, 0x70F),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StderrTail(String);

impl StderrTail {
    pub fn from_stderr(stderr: &[u8]) -> Self {
        let home = std::env::var(HOME_VARIABLE).ok().filter(|home| !home.is_empty());
        let text = String::from_utf8_lossy(stderr);
        let lines: Vec<String> = text
            .lines()
            .map(|line| line.chars().filter(|c| !is_invisible(*c)).collect::<String>())
            .filter(|line| is_cause(line))
            .map(|line| match &home {
                Some(home) => line.replace(home.as_str(), HOME_ALIAS),
                None => line,
            })
            .map(|line| {
                line.split_whitespace()
                    .map(|word| if is_sensitive_word(word) { REDACTED } else { word })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        let joined = lines[lines.len().saturating_sub(TAIL_MAX_LINES)..].join(LINE_SEPARATOR);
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

fn is_invisible(character: char) -> bool {
    let code = u32::from(character);
    character.is_control()
        || FORMAT_CHARACTER_RANGES.iter().any(|(low, high)| (*low..=*high).contains(&code))
}

fn is_cause(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    line.chars().any(char::is_alphanumeric)
        && !lower.trim_start().starts_with(REMOTE_PREFIX)
        && !BOILERPLATE.iter().any(|boilerplate| lower.contains(boilerplate))
}

fn is_sensitive_word(word: &str) -> bool {
    let trimmed = word.trim_matches(&WORD_TRIM[..]);
    let interior_label = trimmed.trim_end_matches(LABEL_MARKER).contains(LABEL_MARKER);
    let bare_host = !trimmed.contains(PATH_SEPARATOR) && trimmed.contains(HOST_MARKER);
    let token = trimmed.len() >= TOKEN_MIN_LEN
        && trimmed.chars().all(|c| c.is_alphanumeric() || TOKEN_EXTRA.contains(&c));
    trimmed.contains(URL_MARKER)
        || trimmed.contains(ACCOUNT_MARKER)
        || interior_label
        || bare_host
        || token
}
