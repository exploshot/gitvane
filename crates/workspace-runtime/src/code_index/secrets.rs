use super::text::word_parts;

const PATH_SEPARATOR: char = '/';
const ENVIRONMENT_FILE_PREFIX: &str = ".env";
const ENVIRONMENT_TEMPLATE_SUFFIXES: [&str; 4] = [".example", ".sample", ".template", ".dist"];
const SECRET_FILE_SUFFIXES: [&str; 18] = [
    ".pem",
    ".key",
    ".p12",
    ".pfx",
    ".jks",
    ".keystore",
    ".kdbx",
    ".ppk",
    ".tfstate",
    ".tfstate.backup",
    ".tfvars",
    ".docker/config.json",
    ".crt",
    ".cer",
    ".cert",
    ".env",
    ".p8",
    ".der",
];
const SECRET_FILE_NAMES: [&str; 20] = [
    "kubeconfig",
    ".dockercfg",
    ".dockerconfigjson",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    ".netrc",
    "_netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".htpasswd",
    ".git-credentials",
    "credentials",
    "credentials.json",
    "secrets.json",
    "secrets.toml",
    "secrets.yaml",
    "secrets.yml",
];
const TOKEN_PREFIXES: [&str; 23] = [
    "glrt-",
    "hf_",
    "SG.",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "sk-",
    "sk_live_",
    "rk_live_",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxs-",
    "xapp-",
    "npm_",
    "AKIA",
    "ASIA",
    "AIza",
    "eyJ",
];
const TOKEN_MIN_BYTES: usize = 20;
const SIGN_IN_TOKEN_PREFIXES: [&str; 4] = ["ya29.", "1//0", "sk-ant-oat", "sk-ant-ort"];
const KEY_BLOCK_BEGIN: &str = "-----BEGIN ";
const KEY_BLOCK_END: &str = "-----END ";
const KEY_BLOCK_LABEL: &str = "PRIVATE KEY";
const KEY_LINE_MIN_BYTES: usize = 60;
const KEY_RUN_MIN_LINES: usize = 3;
const CODE_PUNCTUATION: [char; 5] = ['(', ')', '{', '}', ';'];
const URL_SCHEME_END: &str = "://";
const PASSWORD_KEYS: [&str; 2] = ["password", "passwd"];
const PASSWORD_MIN_BYTES: usize = 6;
const SECRET_KEYS: [&str; 15] = [
    "api_key",
    "api-key",
    "apikey",
    "secret",
    "secret_key",
    "secret_key_base",
    "access_key",
    "accesskey",
    "private_key",
    "privatekey",
    "access_token",
    "refresh_token",
    "accountkey",
    "auth_token",
    "api_token",
];
const ENVIRONMENT_KEYS: [&str; 4] = ["PASS", "PASSPHRASE", "PWD", "TOKEN"];
const ENVIRONMENT_JOINER: char = '_';
const CONFIG_FILE_SUFFIXES: [&str; 8] =
    [".yaml", ".yml", ".toml", ".ini", ".cfg", ".conf", ".env", ".properties"];
const LOCATION_STARTS: [char; 2] = ['/', '.'];
const SECRET_MIN_BYTES: usize = 8;
const GENERATED_MIN_BYTES: usize = 20;
const VALUE_SCAN_BYTES: usize = 256;
const WORD_MIN_BYTES: usize = 3;
const NAME_JOINERS: [char; 2] = ['_', '-'];
const TYPE_JOINERS: [char; 3] = ['|', '?', ','];
const TYPE_WORDS: [&str; 45] = [
    "array",
    "base64",
    "big",
    "bigint64",
    "biguint64",
    "buffer",
    "bytes",
    "clamped",
    "config",
    "credential",
    "credentials",
    "data",
    "digest",
    "ed25519",
    "float32",
    "float64",
    "int16",
    "int32",
    "int64",
    "int8",
    "key",
    "null",
    "object",
    "option",
    "optional",
    "pair",
    "password",
    "private",
    "provider",
    "public",
    "secret",
    "sha256",
    "sha512",
    "str",
    "string",
    "text",
    "token",
    "type",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "undefined",
    "value",
    "x25519",
];
const WORD_SEPARATORS: [char; 7] = ['_', '-', '.', '/', ':', '[', ']'];
const ORDINARY_WORD_MAX_LETTERS: usize = 24;
const ORDINARY_WORD_MAX_DIGITS: usize = 5;
const TYPE_SEPARATOR: char = ':';
const TYPE_SCAN_BYTES: usize = 64;
const TYPE_ENDS: [char; 7] = ['(', ')', '{', '}', ';', '"', '='];
const LITERAL_MARKS: [char; 3] = ['b', 'r', '#'];
const REFERENCE_STARTS: [char; 3] = ['$', '<', '{'];
const PATH_JOINER: &str = "::";
const DIFF_MARKS: [char; 3] = ['+', '-', ' '];
const KEY_BODY_WIDTHS: [usize; 2] = [64, 70];
const QUOTES: [char; 2] = ['"', '\''];
const BARE_ASSIGNMENT: char = '=';
const VALUE_ENDS: [char; 4] = ['&', ';', '"', '\''];
const TRAILING_COMMENTS: [char; 2] = ['#', '/'];
const QUERY_SEPARATOR: char = '&';
const LIST_SEPARATOR: char = ',';
const EXPRESSION_MARKS: [char; 4] = ['[', '<', '$', '&'];
const ASSIGNMENTS: [char; 2] = ['=', ':'];

pub fn is_secret_path(path: &str) -> bool {
    let path = match git_engine::readable_path(path) {
        Some(name) => name,
        None => path.to_owned(),
    }
    .to_ascii_lowercase();
    path.rsplit(PATH_SEPARATOR).next().is_some_and(|name| {
        let ends_with = |suffixes: &[&str]| suffixes.iter().any(|suffix| path.ends_with(suffix));
        SECRET_FILE_NAMES.contains(&name)
            || ends_with(&SECRET_FILE_SUFFIXES)
            || (name.starts_with(ENVIRONMENT_FILE_PREFIX)
                && !ends_with(&ENVIRONMENT_TEMPLATE_SUFFIXES))
    })
}

pub fn secret_lines(lines: &[&str]) -> Vec<bool> {
    let mut in_key_block = false;
    let mut after_key_body = false;
    lines
        .iter()
        .map(|line| {
            let labelled = line.contains(KEY_BLOCK_LABEL);
            let begins = labelled && line.contains(KEY_BLOCK_BEGIN);
            in_key_block |= begins;
            let key_tail = after_key_body && any_diff_side(line, holds_key_tail);
            after_key_body = any_diff_side(line, holds_key_width);
            let secret = in_key_block
                || holds_token(line)
                || holds_url_password(line)
                || holds_assigned(line)
                || (labelled && line.contains(KEY_BLOCK_END))
                || after_key_body
                || key_tail;
            in_key_block &= !(labelled && line.contains(KEY_BLOCK_END))
                && (begins || !line.contains(CODE_PUNCTUATION));
            secret
        })
        .collect()
}

pub(crate) fn holds_key_marker(line: &str) -> bool {
    line.contains(KEY_BLOCK_LABEL)
        && (line.contains(KEY_BLOCK_BEGIN) || line.contains(KEY_BLOCK_END))
}

fn is_key_line(line: &str) -> bool {
    let line = line.trim();
    line.len() >= KEY_LINE_MIN_BYTES
        && line.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
}

pub(crate) fn secret_hunk_lines(lines: &[&str], key_in_file: bool) -> Vec<bool> {
    let marker = |kind: &str| {
        lines.iter().position(|line| line.contains(KEY_BLOCK_LABEL) && line.contains(kind))
    };
    let begin = marker(KEY_BLOCK_BEGIN);
    let cut_block_end = marker(KEY_BLOCK_END).filter(|end| begin.is_none_or(|begin| begin > *end));
    let mut secret = secret_lines(lines);
    if let Some(end) = cut_block_end {
        let above = lines[..end].iter().rev();
        let cut_block = above.take_while(|line| !line.contains(CODE_PUNCTUATION)).count();
        secret[end - cut_block..=end].fill(true);
    }
    let shortest_run = if key_in_file { 1 } else { KEY_RUN_MIN_LINES };
    let mut start = 0;
    for run in lines.chunk_by(|line, next| is_key_line(line) == is_key_line(next)) {
        let end = start + run.len();
        if run.len() >= shortest_run && run.iter().all(|line| is_key_line(line)) {
            secret[start..end].fill(true);
        }
        start = end;
    }
    secret
}

fn holds_token(line: &str) -> bool {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))).any(|word| {
        word.len() >= TOKEN_MIN_BYTES
            && TOKEN_PREFIXES
                .iter()
                .filter_map(|prefix| word.strip_prefix(prefix))
                .any(|rest| !is_lowercase_name(rest))
    })
}

pub(crate) fn holds_sign_in_token(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes).lines().any(|line| {
        SIGN_IN_TOKEN_PREFIXES.iter().any(|prefix| {
            line.match_indices(prefix).any(|(start, found)| {
                line[start + found.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    .count()
                    >= TOKEN_MIN_BYTES
            })
        })
    })
}

fn holds_url_password(line: &str) -> bool {
    line.split(URL_SCHEME_END).skip(1).any(|rest| {
        rest.split(|c: char| c == PATH_SEPARATOR || c.is_whitespace())
            .next()
            .and_then(|authority| authority.rsplit_once('@'))
            .and_then(|(user, _)| user.split_once(':'))
            .is_some_and(|(_, password)| !password.is_empty())
    })
}

fn holds_assigned(line: &str) -> bool {
    line.match_indices(ASSIGNMENTS).any(|(at, operator)| {
        let before = &line[..at];
        let rest = &line[at + operator.len()..];
        if operator.starts_with(BARE_ASSIGNMENT)
            && typed_name(before).is_some_and(|name| is_typed_secret(name, rest))
        {
            return true;
        }
        let name = before.trim_end();
        let bare = operator.starts_with(BARE_ASSIGNMENT) && name.len() == before.len();
        let key = name.trim_end_matches(QUOTES);
        if holds_environment_secret(key, bare, rest) {
            return true;
        }
        let password = ends_with_key(key, &PASSWORD_KEYS);
        let secret = ends_with_key(key, &SECRET_KEYS);
        if !password && !secret {
            return false;
        }
        let value = scanned(rest.trim_start());
        (bare && is_bare_password(scanned(rest)))
            || (password && is_literal_password(value))
            || (secret && is_literal_secret(key, value))
    })
}

fn environment_word(key: &str) -> Option<&str> {
    let word =
        key.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != ENVIRONMENT_JOINER).next()?;
    ENVIRONMENT_KEYS
        .iter()
        .filter(|key| ends_with_key(word, &[**key]))
        .map(|key| &word[..word.len() - key.len()])
        .any(|before| before.is_empty() || before.ends_with(ENVIRONMENT_JOINER))
        .then_some(word)
}

fn assigned_literal(value: &str) -> Option<&str> {
    let literal = match value.strip_prefix(QUOTES) {
        Some(quoted) => quoted.split(QUOTES).next(),
        None => value.split_whitespace().next(),
    };
    literal.filter(|literal| !literal.starts_with(REFERENCE_STARTS))
}

fn holds_environment_secret(key: &str, bare: bool, rest: &str) -> bool {
    let value = scanned(rest.trim_start());
    let word =
        environment_word(key).filter(|word| !word.contains(|c: char| c.is_ascii_lowercase()));
    let (Some(word), Some(literal)) = (word, assigned_literal(value)) else { return false };
    if bare {
        is_bare_password(scanned(rest)) || is_literal_password(value)
    } else {
        word.contains(ENVIRONMENT_JOINER) && is_literal_password(value) && has_digit(literal)
    }
}

fn is_config_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    CONFIG_FILE_SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
        || path
            .rsplit(PATH_SEPARATOR)
            .next()
            .is_some_and(|name| name.starts_with(ENVIRONMENT_FILE_PREFIX))
}

pub fn holds_config_secret(path: &str, lines: &[&str]) -> bool {
    is_config_path(path)
        && lines.iter().any(|line| {
            line.match_indices(ASSIGNMENTS).any(|(at, operator)| {
                let key = line[..at].trim_end().trim_end_matches(QUOTES);
                let value = scanned(line[at + operator.len()..].trim_start());
                environment_word(key).is_some()
                    && is_literal_password(value)
                    && assigned_literal(value).is_some_and(|literal| {
                        has_digit(literal)
                            && literal.contains(char::is_alphabetic)
                            && !literal.starts_with(LOCATION_STARTS)
                            && !literal.contains(URL_SCHEME_END)
                    })
            })
        })
}

fn typed_name(before: &str) -> Option<&str> {
    let start = before.floor_char_boundary(before.len().saturating_sub(TYPE_SCAN_BYTES));
    let (at, _) = before[start..].rmatch_indices(TYPE_SEPARATOR).find(|(at, _)| {
        !before[..start + at].ends_with(TYPE_SEPARATOR)
            && !before[start + at + 1..].starts_with(TYPE_SEPARATOR)
    })?;
    let (name, annotation) = before.split_at(start + at);
    (!annotation.contains(TYPE_ENDS)).then(|| name.trim_end())
}

fn is_typed_secret(name: &str, rest: &str) -> bool {
    let password = ends_with_key(name, &PASSWORD_KEYS);
    if !password && !ends_with_key(name, &SECRET_KEYS) {
        return false;
    }
    let shortest = if password { PASSWORD_MIN_BYTES } else { SECRET_MIN_BYTES };
    scanned(rest.trim_start())
        .trim_start_matches(LITERAL_MARKS)
        .strip_prefix(QUOTES)
        .and_then(|quoted| quoted.split(QUOTES).next())
        .is_some_and(|literal| {
            literal.len() >= shortest
                && !literal.contains(char::is_whitespace)
                && !literal.starts_with(REFERENCE_STARTS)
                && (!is_ordinary(literal) || (password && has_digit(literal)))
        })
}

fn is_ordinary(literal: &str) -> bool {
    is_plain_word(literal)
        || !literal.contains(char::is_alphanumeric)
        || literal.split(WORD_SEPARATORS).filter(|word| !word.is_empty()).all(|word| {
            let parts = if is_mixed(word) { word_parts(word) } else { vec![word] };
            parts.iter().all(|part| is_ordinary_word(part))
                && (parts.len() == 1 || parts.len() * WORD_MIN_BYTES <= word.len())
        })
}

fn is_ordinary_word(word: &str) -> bool {
    let letters = word.trim_end_matches(|c: char| c.is_ascii_digit());
    letters.len() <= ORDINARY_WORD_MAX_LETTERS
        && word.len() - letters.len() <= ORDINARY_WORD_MAX_DIGITS
        && letters.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn is_lowercase_name(text: &str) -> bool {
    text.contains(NAME_JOINERS)
        && !text.contains(|c: char| c.is_ascii_uppercase())
        && is_ordinary(text)
}

fn ends_with_key(name: &str, keys: &[&str]) -> bool {
    let name = name.as_bytes();
    keys.iter().any(|key| {
        name.len()
            .checked_sub(key.len())
            .is_some_and(|start| name[start..].eq_ignore_ascii_case(key.as_bytes()))
    })
}

fn scanned(value: &str) -> &str {
    &value[..value.floor_char_boundary(VALUE_SCAN_BYTES)]
}

fn any_diff_side(line: &str, test: fn(&str) -> bool) -> bool {
    test(line.trim()) || line.strip_prefix(DIFF_MARKS).is_some_and(|line| test(line.trim()))
}

fn is_key_text(line: &str) -> bool {
    line.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
}

fn holds_key_tail(line: &str) -> bool {
    !line.is_empty()
        && KEY_BODY_WIDTHS.iter().any(|width| line.len() <= *width)
        && is_key_text(line)
}

fn is_mixed(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_uppercase())
        && text.contains(|c: char| c.is_ascii_lowercase())
}

fn has_digit(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_digit())
}

fn holds_key_width(line: &str) -> bool {
    KEY_BODY_WIDTHS.contains(&line.len()) && is_key_text(line) && is_mixed(line) && has_digit(line)
}

fn is_literal_secret(key: &str, value: &str) -> bool {
    if let Some(quoted) = value.strip_prefix(QUOTES) {
        return quoted.split(QUOTES).next().is_some_and(|literal| {
            literal.len() >= SECRET_MIN_BYTES
                && !literal.contains(char::is_whitespace)
                && !literal.starts_with(REFERENCE_STARTS)
                && !is_plain_word(literal)
        });
    }
    let mut words = value.split_whitespace();
    words.next().is_some_and(|word| {
        word.len() >= SECRET_MIN_BYTES
            && !word.contains(PATH_JOINER)
            && !word.ends_with(LIST_SEPARATOR)
            && (is_unquoted_password(word)
                || (!is_code_name(key)
                    && is_random_letters(word)
                    && words.next().is_none_or(|next| next.starts_with(TRAILING_COMMENTS))))
    })
}

fn is_plain_word(literal: &str) -> bool {
    let mut letters = literal.chars();
    if !literal.is_ascii() {
        return letters.all(char::is_alphabetic);
    }
    letters.next().is_some_and(|first| first.is_ascii_uppercase())
        && letters.all(|letter| letter.is_ascii_lowercase())
}

fn is_code_name(key: &str) -> bool {
    key.rsplit(|c: char| !c.is_ascii_alphanumeric() && !NAME_JOINERS.contains(&c))
        .next()
        .is_some_and(|name| is_mixed(name) && !name.contains(NAME_JOINERS))
}

fn is_type_word(part: &str) -> bool {
    TYPE_WORDS.contains(&part.trim_matches(NAME_JOINERS).to_ascii_lowercase().as_str())
}

fn is_type_name(word: &str) -> bool {
    word.split(TYPE_JOINERS)
        .filter(|name| !name.is_empty())
        .all(|name| word_parts(name).into_iter().all(is_type_word))
}

fn is_random_letters(word: &str) -> bool {
    let parts = word_parts(word);
    word.chars().all(|c| c.is_ascii_alphanumeric() || NAME_JOINERS.contains(&c))
        && is_mixed(word)
        && parts.len() > 1
        && !parts.iter().any(|part| is_type_word(part))
        && (word.starts_with(|c: char| c.is_ascii_uppercase())
            || parts.iter().any(|part| part.len() == 1)
            || parts.len() * WORD_MIN_BYTES > word.len())
}

fn is_bare_password(value: &str) -> bool {
    let ends = |c: char| c.is_whitespace() || VALUE_ENDS.contains(&c);
    value.split(ends).next().is_some_and(is_generated)
        || value.split(|c: char| c.is_whitespace() || c == QUERY_SEPARATOR).next().is_some_and(
            |word| {
                word.len() >= PASSWORD_MIN_BYTES
                    && !word.contains(CODE_PUNCTUATION)
                    && !word.contains(EXPRESSION_MARKS)
                    && !word.contains(QUOTES)
                    && !word.ends_with(LIST_SEPARATOR)
            },
        )
}

fn is_generated(word: &str) -> bool {
    word.len() >= GENERATED_MIN_BYTES && is_key_text(word) && is_mixed(word) && has_digit(word)
}

fn is_literal_password(value: &str) -> bool {
    match value.strip_prefix(QUOTES) {
        Some(quoted) => quoted.split(QUOTES).next().is_some_and(|literal| {
            literal.len() >= PASSWORD_MIN_BYTES && !literal.contains(char::is_whitespace)
        }),
        None => value.split_whitespace().next().is_some_and(is_unquoted_password),
    }
}

fn is_unquoted_password(word: &str) -> bool {
    word.len() >= PASSWORD_MIN_BYTES
        && has_digit(word)
        && !word.contains(CODE_PUNCTUATION)
        && !word.contains(EXPRESSION_MARKS)
        && !is_type_name(word)
}
