use git2::FileFavor;
use shared_errors::Error;

const OPERATION: &str = "rebase strategy option";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhitespaceMode {
    Normal,
    IgnoreChange,
    IgnoreAll,
    IgnoreAtEol,
    IgnoreCrAtEol,
}

impl Default for WhitespaceMode {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameMode {
    Unspecified,
    Enabled(Option<u16>),
    Disabled,
}

impl Default for RenameMode {
    fn default() -> Self {
        Self::Unspecified
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffAlgorithm {
    Myers,
    Minimal,
    Patience,
    Histogram,
}

impl Default for DiffAlgorithm {
    fn default() -> Self {
        Self::Histogram
    }
}

#[derive(Clone)]
pub(crate) struct MergeOptions {
    pub file_favor: FileFavor,
    pub whitespace: WhitespaceMode,
    pub renormalize: bool,
    pub renames: RenameMode,
    pub diff_algorithm: DiffAlgorithm,
    pub subtree_shift: Option<Vec<u8>>,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            file_favor: FileFavor::Normal,
            whitespace: WhitespaceMode::default(),
            renormalize: false,
            renames: RenameMode::default(),
            diff_algorithm: DiffAlgorithm::default(),
            subtree_shift: None,
        }
    }
}

fn unknown(token: &str) -> Error {
    Error::Git {
        operation: OPERATION,
        detail: format!("unknown option for merge strategy: {token}"),
    }
}

fn malformed(token: &str) -> Error {
    Error::Git {
        operation: OPERATION,
        detail: format!("invalid value for merge strategy option: {token}"),
    }
}

fn tokenize(raw: &str) -> Result<Vec<String>, Error> {
    let mut characters = raw.chars().peekable();
    let mut tokens = Vec::new();
    loop {
        while matches!(characters.peek(), Some(next) if next.is_whitespace()) {
            characters.next();
        }
        if characters.peek().is_none() {
            break;
        }
        let mut token = String::new();
        if characters.peek() == Some(&'"') {
            characters.next();
            loop {
                match characters.next() {
                    None => return Err(malformed(raw)),
                    Some('"') => break,
                    Some('\\') => match characters.next() {
                        Some(escaped) => token.push(escaped),
                        None => return Err(malformed(raw)),
                    },
                    Some(other) => token.push(other),
                }
            }
        } else {
            while matches!(characters.peek(), Some(next) if !next.is_whitespace()) {
                let Some(next) = characters.next() else { break };
                token.push(next);
            }
        }
        tokens.push(token);
    }
    Ok(tokens)
}

pub(crate) fn parse_strategy_options(raw: &[u8]) -> Result<MergeOptions, Error> {
    let text = std::str::from_utf8(raw)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let mut options = MergeOptions::default();
    for raw_token in tokenize(text)? {
        // strategy_opts holds a quoted bare name on this engine's git and
        // an unquoted "--option" token on another; both name one option
        // (NGG-4248 join16, exp-join16/seq/t4).
        let token = match raw_token.strip_prefix("--") {
            Some(rest) => rest.to_owned(),
            None => raw_token,
        };
        match token.as_str() {
            "" => continue,
            "ours" => options.file_favor = FileFavor::Ours,
            "theirs" => options.file_favor = FileFavor::Theirs,
            "ignore-space-change" => options.whitespace = WhitespaceMode::IgnoreChange,
            "ignore-all-space" => options.whitespace = WhitespaceMode::IgnoreAll,
            "ignore-space-at-eol" => options.whitespace = WhitespaceMode::IgnoreAtEol,
            "ignore-cr-at-eol" => options.whitespace = WhitespaceMode::IgnoreCrAtEol,
            "renormalize" => options.renormalize = true,
            "no-renormalize" => options.renormalize = false,
            "find-renames" => options.renames = RenameMode::Enabled(None),
            "no-renames" => options.renames = RenameMode::Disabled,
            "subtree" => options.subtree_shift = Some(Vec::new()),
            _ if token.starts_with("find-renames=") => {
                let threshold =
                    token["find-renames=".len()..].parse::<u16>().map_err(|_| malformed(&token))?;
                options.renames = RenameMode::Enabled(Some(threshold));
            }
            _ if token.starts_with("diff-algorithm=") => {
                let algorithm = &token["diff-algorithm=".len()..];
                options.diff_algorithm = match algorithm {
                    "myers" | "default" => DiffAlgorithm::Myers,
                    "minimal" => DiffAlgorithm::Minimal,
                    "patience" => DiffAlgorithm::Patience,
                    "histogram" => DiffAlgorithm::Histogram,
                    _ => return Err(malformed(&token)),
                };
            }
            _ if token.starts_with("subtree=") => {
                options.subtree_shift = Some(token["subtree=".len()..].as_bytes().to_vec());
            }
            _ => return Err(unknown(&token)),
        }
    }
    Ok(options)
}
