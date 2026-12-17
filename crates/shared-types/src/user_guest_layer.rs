use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use std::collections::HashSet;

pub const MAX_NAME_BYTES: usize = 64;
const SHA256_HEX_BYTES: usize = 64;
pub const USER_LAYER_BUILD_PROGRESS_EVENT: &str = "user-layer-build-progress";
const MAX_PACKAGE_BYTES: usize = 128;
const MAX_PACKAGES: usize = 64;
const PINNED_FLAKE_PREFIX: &str = "nixpkgs#";
const INVALID_USER_LAYER_REQUEST: &str = "invalid user guest layer request";
const NAME_REASON: &str = "layer name must start with a lowercase letter and use only lowercase letters, digits and hyphens, at most 64 bytes";
const SOURCE_REASON: &str =
    "give either Nixpkgs attributes or a flake reference, not both and not neither";
const PACKAGE_COUNT_REASON: &str = "too many Nixpkgs attributes, at most 64";
const PACKAGE_REASON: &str = "Nixpkgs attribute names must be unique and use only letters, digits, underscores, hyphens and dots";
const FLAKE_REASON: &str = "flake reference must look like nixpkgs#attribute";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserLayerBuildRequest {
    pub name: String,
    pub packages: Vec<String>,
    pub flake_ref: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserLayerStatus {
    pub name: String,
    pub active: bool,
    pub installed: bool,
    pub corrupt: bool,
    pub incompatible: bool,
    pub nixpkgs_revision: Option<String>,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
    pub unverified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserLayerAttachment {
    pub name: String,
    pub sha256: String,
}

impl UserLayerAttachment {
    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.name)
            || self.sha256.len() != SHA256_HEX_BYTES
            || !self
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UserLayerBuildStage {
    Fetching,
    Starting,
    Building,
    Installing,
    Activating,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserLayerBuildProgress {
    pub name: String,
    pub stage: UserLayerBuildStage,
    pub completed_units: u64,
    pub total_units: u64,
}

impl UserLayerBuildRequest {
    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.name) {
            return Err(invalid_because(NAME_REASON));
        }
        if self.packages.is_empty() == self.flake_ref.is_none() {
            return Err(invalid_because(SOURCE_REASON));
        }
        if self.packages.len() > MAX_PACKAGES {
            return Err(invalid_because(PACKAGE_COUNT_REASON));
        }
        let mut seen = HashSet::new();
        if self
            .packages
            .iter()
            .any(|package| !valid_package(package) || !seen.insert(package.as_str()))
        {
            return Err(invalid_because(PACKAGE_REASON));
        }
        if self.flake_ref.as_deref().is_some_and(|reference| {
            reference
                .strip_prefix(PINNED_FLAKE_PREFIX)
                .is_none_or(|attribute| !valid_package(attribute))
        }) {
            return Err(invalid_because(FLAKE_REASON));
        }
        Ok(())
    }
}

pub fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES
        && name.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_package(package: &str) -> bool {
    package.len() <= MAX_PACKAGE_BYTES
        && package.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .next()
                    .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        })
}

fn invalid() -> Error {
    invalid_because(INVALID_USER_LAYER_REQUEST)
}

fn invalid_because(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
