use store::engine::ENGINE_FORMAT;

const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");
const COMMIT_MAX_LENGTH: usize = 40;
const COMMIT_OPEN: &str = " (";
const COMMIT_CLOSE: &str = ")";
const SCHEMA_LABEL: &str = " schema ";
const TAG_PREFIX: char = 'v';
const DEVELOPMENT_BUILD: &str = " development build";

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

fn with_commit(version: &str, commit: BuildCommit) -> String {
    match commit {
        BuildCommit::Known(short) => format!("{version}{COMMIT_OPEN}{short}{COMMIT_CLOSE}"),
        BuildCommit::Unknown => version.to_owned(),
    }
}

pub fn format_version(version: &str, commit: BuildCommit, schema: u32) -> String {
    format!("{}{SCHEMA_LABEL}{schema}", with_commit(version, commit))
}

pub fn product_version(release_tag: Option<&str>, commit: Option<&'static str>) -> String {
    let version = match release_tag {
        Some(tag) => released_version(tag).to_owned(),
        None => format!("{PACKAGE_VERSION}{DEVELOPMENT_BUILD}"),
    };
    with_commit(&version, resolve_commit(commit))
}

fn released_version(release_tag: &str) -> &str {
    release_tag.trim_start_matches(TAG_PREFIX)
}

pub fn version_label(release_tag: Option<&str>, commit: Option<&'static str>) -> String {
    let version = match release_tag {
        Some(tag) => released_version(tag),
        None => PACKAGE_VERSION,
    };
    format_version(version, resolve_commit(commit), ENGINE_FORMAT)
}
