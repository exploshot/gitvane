use store::engine::ENGINE_FORMAT;

const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");
const COMMIT_MAX_LENGTH: usize = 40;
const COMMIT_OPEN: &str = " (";
const COMMIT_CLOSE: &str = ")";
const SCHEMA_LABEL: &str = " schema ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildCommit {
    Known(&'static str),
    Unknown,
}

const fn is_commit_text(candidate: &str) -> bool {
    let bytes = candidate.as_bytes();
    if bytes.is_empty() || bytes.len() > COMMIT_MAX_LENGTH {
        return false;
    }
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_hexdigit() {
            return false;
        }
        index += 1;
    }
    true
}

pub const fn resolve_commit(value: Option<&'static str>) -> BuildCommit {
    match value {
        Some(candidate) if is_commit_text(candidate) => BuildCommit::Known(candidate),
        _ => BuildCommit::Unknown,
    }
}

pub fn format_version(version: &str, commit: BuildCommit, schema: u32) -> String {
    match commit {
        BuildCommit::Known(short) => {
            format!("{version}{COMMIT_OPEN}{short}{COMMIT_CLOSE}{SCHEMA_LABEL}{schema}")
        }
        BuildCommit::Unknown => format!("{version}{SCHEMA_LABEL}{schema}"),
    }
}

pub fn version_label(commit: Option<&'static str>) -> String {
    format_version(PACKAGE_VERSION, resolve_commit(commit), ENGINE_FORMAT)
}
