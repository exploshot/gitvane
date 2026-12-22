const PATH_SEPARATOR: char = '/';
const ENVIRONMENT_FILE_PREFIX: &str = ".env";
const ENVIRONMENT_TEMPLATE_SUFFIXES: [&str; 4] = [".example", ".sample", ".template", ".dist"];
const SECRET_FILE_SUFFIXES: [&str; 8] =
    [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".ppk"];
const SECRET_FILE_NAMES: [&str; 17] = [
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
const TOKEN_PREFIXES: [&str; 20] = [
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

pub(super) fn is_secret_path(path: &str) -> bool {
    let name = path.rsplit(PATH_SEPARATOR).next().map(str::to_ascii_lowercase);
    name.is_some_and(|name| {
        let ends_with = |suffixes: &[&str]| suffixes.iter().any(|suffix| name.ends_with(suffix));
        SECRET_FILE_NAMES.contains(&name.as_str())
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
            in_key_block |= labelled && line.contains(KEY_BLOCK_BEGIN);
            let secret = in_key_block || holds_token(line) || holds_url_password(line);
            in_key_block &=
                !(labelled && line.contains(KEY_BLOCK_END)) && !line.contains(CODE_PUNCTUATION);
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
