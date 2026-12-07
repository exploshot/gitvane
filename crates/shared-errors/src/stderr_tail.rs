const TAIL_MAX_CHARS: usize = 200;
const PASSWD_BUFFER_BYTES: usize = 16384;
const ROOT_HOME: &str = "/";
const ACCOUNT_ROOTS: [&str; 2] = ["/home/", "/Users/"];
const BEARER: &str = "bearer";
const SECRET_KEY_MARKERS: [&str; 4] = ["password=", "token=", "secret=", "key="];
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
const HOME_ALIAS: &str = "~";
const WORD_TRIM: [char; 5] = ['.', ',', ';', '"', '\''];
const TOKEN_MIN_LEN: usize = 20;
const TOKEN_EXTRA: [char; 5] = ['-', '_', '+', '=', '/'];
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
        let home = user_home();
        let text = String::from_utf8_lossy(stderr);
        let cause = text
            .lines()
            .map(|line| line.chars().filter(|c| !is_invisible(*c)).collect::<String>())
            .find(|line| is_cause(line))
            .map(|line| match &home {
                Some(home) => line.replace(home.as_str(), HOME_ALIAS),
                None => line,
            })
            .map(|line| redact_words(&redact_account_paths(&line)));
        Self(match cause {
            Some(line) => line.chars().take(TAIL_MAX_CHARS).collect(),
            None => String::new(),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn suffix(&self) -> String {
        if self.is_empty() { String::new() } else { format!("{LABEL_MARKER} {}", self.0) }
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

fn redact_words(line: &str) -> String {
    let mut after_bearer = false;
    line.split_whitespace()
        .map(|word| {
            let redact = after_bearer || is_sensitive_word(word);
            after_bearer = word.eq_ignore_ascii_case(BEARER);
            if redact { REDACTED } else { word }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn redact_account_paths(line: &str) -> String {
    let mut out = line.to_owned();
    for root in ACCOUNT_ROOTS {
        let mut from = 0;
        while let Some(found) = out.get(from..).and_then(|rest| rest.find(root)) {
            let start = from + found + root.len();
            let end = out
                .get(start..)
                .and_then(|rest| rest.find(|c: char| c == PATH_SEPARATOR || c.is_whitespace()))
                .map_or(out.len(), |offset| start + offset);
            out.replace_range(start..end, REDACTED);
            from = start + REDACTED.len();
        }
    }
    out
}

fn user_home() -> Option<String> {
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; PASSWD_BUFFER_BYTES];
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return None;
    }
    let directory = unsafe { (*result).pw_dir };
    if directory.is_null() {
        return None;
    }
    let home = unsafe { std::ffi::CStr::from_ptr(directory) }.to_str().ok()?;
    if home.is_empty() || home == ROOT_HOME { None } else { Some(home.to_owned()) }
}

fn is_sensitive_word(word: &str) -> bool {
    let trimmed = word.trim_matches(&WORD_TRIM[..]);
    let lower = trimmed.to_ascii_lowercase();
    let interior_label = trimmed.trim_end_matches(LABEL_MARKER).contains(LABEL_MARKER);
    let bare_host = !trimmed.contains(PATH_SEPARATOR) && trimmed.contains(HOST_MARKER);
    let token = trimmed.len() >= TOKEN_MIN_LEN
        && trimmed.chars().all(|c| c.is_alphanumeric() || TOKEN_EXTRA.contains(&c));
    trimmed.contains(URL_MARKER)
        || trimmed.contains(ACCOUNT_MARKER)
        || SECRET_KEY_MARKERS.iter().any(|marker| lower.contains(marker))
        || interior_label
        || bare_host
        || token
}
