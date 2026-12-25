const PATH_SEPARATOR: char = '/';
const ENVIRONMENT_FILE_PREFIX: &str = ".env";
const ENVIRONMENT_TEMPLATE_SUFFIXES: [&str; 4] = [".example", ".sample", ".template", ".dist"];
const SECRET_FILE_SUFFIXES: [&str; 12] = [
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
const KEY_BLOCK_BEGIN: &str = "-----BEGIN ";
const KEY_BLOCK_END: &str = "-----END ";
const KEY_BLOCK_LABEL: &str = "PRIVATE KEY";
const KEY_LINE_MIN_BYTES: usize = 60;
const KEY_RUN_MIN_LINES: usize = 3;
const CODE_PUNCTUATION: [char; 5] = ['(', ')', '{', '}', ';'];
const URL_SCHEME_END: &str = "://";
const PASSWORD_KEYS: [&str; 2] = ["password", "passwd"];
const PASSWORD_MIN_BYTES: usize = 6;
const QUOTES: [char; 2] = ['"', '\''];
const BARE_ASSIGNMENT: char = '=';
const QUERY_SEPARATOR: char = '&';
const LIST_SEPARATOR: char = ',';
const EXPRESSION_MARKS: [char; 4] = ['[', '<', '$', '&'];
const ASSIGNMENTS: [char; 2] = ['=', ':'];

pub fn is_secret_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.rsplit(PATH_SEPARATOR).next().is_some_and(|name| {
        let ends_with = |suffixes: &[&str]| suffixes.iter().any(|suffix| path.ends_with(suffix));
        SECRET_FILE_NAMES.contains(&name)
            || ends_with(&SECRET_FILE_SUFFIXES)
            || (name.starts_with(ENVIRONMENT_FILE_PREFIX)
                && !ends_with(&ENVIRONMENT_TEMPLATE_SUFFIXES))
    })
}

pub(super) fn secret_lines(lines: &[&str]) -> Vec<bool> {
    let mut in_key_block = false;
    lines
        .iter()
        .map(|line| {
            let labelled = line.contains(KEY_BLOCK_LABEL);
            let begins = labelled && line.contains(KEY_BLOCK_BEGIN);
            in_key_block |= begins;
            let secret = in_key_block
                || holds_token(line)
                || holds_url_password(line)
                || holds_assigned_password(line);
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
            && TOKEN_PREFIXES.iter().any(|prefix| word.starts_with(prefix))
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

fn holds_assigned_password(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    PASSWORD_KEYS.iter().flat_map(|key| line.split(*key).skip(1)).any(|rest| {
        let rest = rest.trim_start_matches(QUOTES);
        rest.strip_prefix(BARE_ASSIGNMENT).is_some_and(is_bare_password)
            || rest
                .trim_start()
                .strip_prefix(ASSIGNMENTS)
                .is_some_and(|value| is_literal_password(value.trim_start()))
    })
}

fn is_bare_password(value: &str) -> bool {
    value.split(|c: char| c.is_whitespace() || c == QUERY_SEPARATOR).next().is_some_and(|word| {
        word.len() >= PASSWORD_MIN_BYTES
            && !word.contains(CODE_PUNCTUATION)
            && !word.contains(EXPRESSION_MARKS)
            && !word.contains(QUOTES)
            && !word.ends_with(LIST_SEPARATOR)
    })
}

fn is_literal_password(value: &str) -> bool {
    match value.strip_prefix(QUOTES) {
        Some(quoted) => quoted.split(QUOTES).next().is_some_and(|literal| {
            literal.len() >= PASSWORD_MIN_BYTES && !literal.contains(char::is_whitespace)
        }),
        None => value.split_whitespace().next().is_some_and(|word| {
            word.len() >= PASSWORD_MIN_BYTES
                && word.contains(|c: char| c.is_ascii_digit())
                && !word.contains(CODE_PUNCTUATION)
                && !word.contains(EXPRESSION_MARKS)
        }),
    }
}
