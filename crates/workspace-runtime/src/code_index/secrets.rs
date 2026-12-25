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
const KEY_BLOCK_BEGIN: &str = "-----BEGIN ";
const KEY_BLOCK_END: &str = "-----END ";
const KEY_BLOCK_LABEL: &str = "PRIVATE KEY";
const CODE_PUNCTUATION: [char; 5] = ['(', ')', '{', '}', ';'];
const URL_SCHEME_END: &str = "://";
const PASSWORD_KEYS: [&str; 2] = ["password", "passwd"];
const PASSWORD_MIN_BYTES: usize = 6;
const SECRET_KEYS: [&str; 13] = [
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
    "auth_token",
    "api_token",
];
const SECRET_MIN_BYTES: usize = 8;
const REFERENCE_STARTS: [char; 3] = ['$', '<', '{'];
const PATH_JOINER: &str = "::";
const DIFF_MARKS: [char; 3] = ['+', '-', ' '];
const KEY_BODY_WIDTHS: [usize; 2] = [64, 70];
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

pub fn secret_lines(lines: &[&str]) -> Vec<bool> {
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
                || holds_assigned_password(line)
                || holds_assigned_secret(line)
                || (labelled && line.contains(KEY_BLOCK_END))
                || is_key_body(line);
            in_key_block &= !(labelled && line.contains(KEY_BLOCK_END))
                && (begins || !line.contains(CODE_PUNCTUATION));
            secret
        })
        .collect()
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
    holds_assigned(line, &PASSWORD_KEYS, is_literal_password)
}

fn holds_assigned_secret(line: &str) -> bool {
    holds_assigned(line, &SECRET_KEYS, is_literal_secret)
}

fn holds_assigned(line: &str, keys: &[&str], is_literal: fn(&str) -> bool) -> bool {
    let line = line.to_ascii_lowercase();
    keys.iter().flat_map(|key| line.split(*key).skip(1)).any(|rest| {
        let rest = rest.trim_start_matches(QUOTES);
        rest.strip_prefix(BARE_ASSIGNMENT).is_some_and(is_bare_password)
            || rest
                .trim_start()
                .strip_prefix(ASSIGNMENTS)
                .is_some_and(|value| is_literal(value.trim_start()))
    })
}

fn is_key_body(line: &str) -> bool {
    holds_key_width(line.trim())
        || line.strip_prefix(DIFF_MARKS).is_some_and(|line| holds_key_width(line.trim()))
}

fn holds_key_width(line: &str) -> bool {
    KEY_BODY_WIDTHS.contains(&line.len())
        && line.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        && line.contains(|c: char| c.is_ascii_uppercase())
        && line.contains(|c: char| c.is_ascii_lowercase())
        && line.contains(|c: char| c.is_ascii_digit())
}

fn is_literal_secret(value: &str) -> bool {
    match value.strip_prefix(QUOTES) {
        Some(quoted) => quoted.split(QUOTES).next().is_some_and(|literal| {
            literal.len() >= SECRET_MIN_BYTES
                && !literal.contains(char::is_whitespace)
                && !literal.starts_with(REFERENCE_STARTS)
        }),
        None => {
            is_literal_password(value)
                && value.split_whitespace().next().is_some_and(|word| {
                    word.len() >= SECRET_MIN_BYTES
                        && !word.contains(PATH_JOINER)
                        && !word.ends_with(LIST_SEPARATOR)
                })
        }
    }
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
