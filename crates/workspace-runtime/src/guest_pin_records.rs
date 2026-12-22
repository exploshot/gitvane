use std::collections::HashSet;
use std::error::Error;
use std::fmt;

pub const ARCHITECTURES: [&str; 2] = ["x86_64-linux", "aarch64-linux"];
pub const BASE_LAYER_NAME: &str = "base";
pub const CODEX_LAYER_NAME: &str = "codex";
pub const CLAUDE_CODE_LAYER_NAME: &str = "claude-code";
pub const RUST_TOOLCHAIN_LAYER_NAME: &str = "rust-toolchain";
pub const NIX_BUILDER_LAYER_NAME: &str = "nix-builder";
pub const ANTIGRAVITY_LAYER_NAME: &str = "antigravity";
pub const ARTIFACTS: [&str; 6] = [
    BASE_LAYER_NAME,
    CODEX_LAYER_NAME,
    CLAUDE_CODE_LAYER_NAME,
    RUST_TOOLCHAIN_LAYER_NAME,
    NIX_BUILDER_LAYER_NAME,
    ANTIGRAVITY_LAYER_NAME,
];
const LATER_ARTIFACTS: [&str; 1] = [ANTIGRAVITY_LAYER_NAME];
pub const RELEASE_REPOSITORY: &str = "ghcr.io/exploshot/gitvane-agent-guest";
const REPOSITORY_NAME: &str = "/gitvane-agent-guest";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Debug)]
pub struct PinParseError;

impl fmt::Display for PinParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid guest image pins")
    }
}

impl Error for PinParseError {}

pub struct PinRecord<'a> {
    pub architecture: &'a str,
    pub artifact: &'a str,
    pub reference: &'a str,
    pub manifest_digest: &'a str,
    pub manifest_bytes: u64,
}

pub struct PinSet<'a> {
    pub repository: &'a str,
    pub records: Vec<PinRecord<'a>>,
}

fn valid_digest(value: &str) -> bool {
    value.len() == SHA256_HEX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn parse<'a>(
    source: &'a str,
    expected_repository: Option<&str>,
) -> Result<PinSet<'a>, PinParseError> {
    let mut repository = None;
    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut architectures = HashSet::new();
    for line in source.lines() {
        let (key, value) = line.split_once('=').ok_or(PinParseError)?;
        let (architecture, artifact) = key.split_once('/').ok_or(PinParseError)?;
        if !ARCHITECTURES.contains(&architecture)
            || !ARTIFACTS.contains(&artifact)
            || !seen.insert(key)
        {
            return Err(PinParseError);
        }
        architectures.insert(architecture);
        let mut fields = value.split(' ');
        let reference = fields.next().ok_or(PinParseError)?;
        let manifest_digest = fields.next().ok_or(PinParseError)?;
        let manifest_bytes: u64 =
            fields.next().ok_or(PinParseError)?.parse().map_err(|_| PinParseError)?;
        if fields.next().is_some()
            || !valid_digest(manifest_digest)
            || !(1..=MAX_MANIFEST_BYTES).contains(&manifest_bytes)
        {
            return Err(PinParseError);
        }
        let (current_repository, oci_digest) =
            reference.split_once("@sha256:").ok_or(PinParseError)?;
        let valid_repository = current_repository == RELEASE_REPOSITORY
            || current_repository.strip_suffix(REPOSITORY_NAME).is_some_and(|host| {
                !host.is_empty()
                    && !host.contains('/')
                    && host
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))
            });
        if !valid_repository
            || !valid_digest(oci_digest)
            || expected_repository.is_some_and(|expected| expected != current_repository)
            || repository.is_some_and(|previous| previous != current_repository)
        {
            return Err(PinParseError);
        }
        repository = Some(current_repository);
        records.push(PinRecord {
            architecture,
            artifact,
            reference,
            manifest_digest,
            manifest_bytes,
        });
    }
    let repository = repository.ok_or(PinParseError)?;
    let release = repository == RELEASE_REPOSITORY;
    if (release && architectures.len() != ARCHITECTURES.len())
        || architectures.iter().any(|architecture| {
            ARTIFACTS
                .iter()
                .filter(|artifact| !LATER_ARTIFACTS.contains(artifact))
                .any(|artifact| !seen.contains(format!("{architecture}/{artifact}").as_str()))
        })
        || LATER_ARTIFACTS.iter().any(|artifact| {
            let pinned = architectures
                .iter()
                .filter(|architecture| seen.contains(format!("{architecture}/{artifact}").as_str()))
                .count();
            pinned != 0 && pinned != architectures.len()
        })
    {
        return Err(PinParseError);
    }
    Ok(PinSet { repository, records })
}
