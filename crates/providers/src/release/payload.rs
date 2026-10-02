use std::collections::BTreeMap;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    Ecosystem, MAX_DEPENDENCY_VERSION_BYTES, ReleaseAvailability, ReleaseState,
};

use super::{ReleaseRequest, rejected};

pub const MAX_RELEASE_JSON_DEPTH: usize = 32;
pub const MAX_RELEASE_JSON_NODES: usize = 500_000;
pub const MAX_RELEASE_RECORDS: usize = 20_000;
const INITIAL_SEMVER_COMPONENT: u64 = 0;
const MAX_RELEASE_STRING_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
struct CratePayload {
    #[serde(rename = "crate")]
    package: CrateIdentity,
    versions: Vec<CrateVersion>,
}

#[derive(Deserialize)]
struct CrateIdentity {
    name: String,
}

#[derive(Deserialize)]
struct CrateVersion {
    num: String,
    yanked: bool,
}

#[derive(Deserialize)]
struct NpmPayload {
    name: String,
    versions: UniqueVersions,
}

#[derive(Deserialize)]
struct NpmVersion {
    version: String,
    name: String,
}

struct UniqueVersions(BTreeMap<String, NpmVersion>);

impl<'de> Deserialize<'de> for UniqueVersions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct VersionsVisitor;
        impl<'de> Visitor<'de> for VersionsVisitor {
            type Value = UniqueVersions;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a bounded map of unique release versions")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut versions = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, NpmVersion>()? {
                    if versions.len() >= MAX_RELEASE_RECORDS
                        || versions.insert(key, value).is_some()
                    {
                        return Err(serde::de::Error::custom(
                            "duplicate or excessive release versions",
                        ));
                    }
                }
                Ok(UniqueVersions(versions))
            }
        }
        deserializer.deserialize_map(VersionsVisitor)
    }
}

pub(super) fn parse(request: &ReleaseRequest, bytes: &[u8]) -> Result<ReleaseAvailability> {
    let ecosystem = request.ecosystem();
    check_depth(ecosystem, bytes)?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| invalid(ecosystem, "invalid JSON"))?;
    check_value(ecosystem, &value, &mut 0)?;
    let mut versions = Vec::new();
    match ecosystem {
        Ecosystem::CratesIo => {
            let payload: CratePayload = serde_json::from_slice(bytes)
                .map_err(|_| invalid(ecosystem, "invalid crates.io metadata"))?;
            if payload.package.name != request.package().as_str()
                || payload.versions.is_empty()
                || payload.versions.len() > MAX_RELEASE_RECORDS
            {
                return Err(invalid(ecosystem, "package identity or release population mismatch"));
            }
            let mut seen = std::collections::BTreeSet::new();
            for record in payload.versions {
                let version = parse_version(ecosystem, &record.num)?;
                if !seen.insert(record.num) {
                    return Err(invalid(ecosystem, "duplicate release"));
                }
                if !record.yanked && version.pre.is_empty() {
                    versions.push(version);
                }
            }
        }
        Ecosystem::Npm => {
            let payload: NpmPayload = serde_json::from_slice(bytes)
                .map_err(|_| invalid(ecosystem, "invalid npm metadata"))?;
            if payload.name != request.package().as_str() || payload.versions.0.is_empty() {
                return Err(invalid(ecosystem, "package identity or release population mismatch"));
            }
            for (key, record) in payload.versions.0 {
                if key != record.version || record.name != payload.name {
                    return Err(invalid(ecosystem, "release identity mismatch"));
                }
                let version = parse_version(ecosystem, &record.version)?;
                if version.pre.is_empty() {
                    versions.push(version);
                }
            }
        }
    }
    let Some(installed) = &request.installed else {
        return Ok(ReleaseAvailability::default());
    };
    let mut within = None;
    for version in &versions {
        if request.constraint.matches(version)? && within.is_none_or(|current| version > current) {
            within = Some(version);
        }
    }
    let latest = versions.iter().max();
    match latest {
        Some(version) => Ok(ReleaseAvailability {
            latest_stable_overall: Some(version.to_string()),
            latest_within_constraint: within.map(ToString::to_string),
            major_upgrade: version.major > installed.major
                || (installed.major == INITIAL_SEMVER_COMPONENT
                    && version.major == installed.major
                    && (version.minor > installed.minor
                        || (installed.minor == INITIAL_SEMVER_COMPONENT
                            && version.minor == installed.minor
                            && version.patch > installed.patch))),
            state: ReleaseState::Known,
        }),
        None => Ok(ReleaseAvailability::default()),
    }
}

pub(super) fn parse_version(ecosystem: Ecosystem, value: &str) -> Result<semver::Version> {
    if value.len() > MAX_DEPENDENCY_VERSION_BYTES {
        return Err(invalid(ecosystem, "version exceeds bound"));
    }
    semver::Version::parse(value).map_err(|_| invalid(ecosystem, "invalid release version"))
}

fn check_depth(ecosystem: Ecosystem, bytes: &[u8]) -> Result<()> {
    let mut depth = 0_usize;
    let mut string = false;
    let mut escaped = false;
    for byte in bytes {
        if string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                string = false;
            }
        } else {
            match byte {
                b'"' => string = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > MAX_RELEASE_JSON_DEPTH {
                        return Err(invalid(ecosystem, "JSON depth exceeds bound"));
                    }
                }
                b']' | b'}' => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| invalid(ecosystem, "invalid JSON depth"))?
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn check_value(ecosystem: Ecosystem, value: &serde_json::Value, nodes: &mut usize) -> Result<()> {
    *nodes += 1;
    if *nodes > MAX_RELEASE_JSON_NODES {
        return Err(invalid(ecosystem, "JSON nodes exceed bound"));
    }
    match value {
        serde_json::Value::Array(values) => {
            if values.len() > MAX_RELEASE_RECORDS {
                return Err(invalid(ecosystem, "JSON records exceed bound"));
            }
            for value in values {
                check_value(ecosystem, value, nodes)?;
            }
        }
        serde_json::Value::Object(values) => {
            if values.len() > MAX_RELEASE_RECORDS {
                return Err(invalid(ecosystem, "JSON records exceed bound"));
            }
            for (key, value) in values {
                if key.len() > MAX_RELEASE_STRING_BYTES {
                    return Err(invalid(ecosystem, "JSON key exceeds bound"));
                }
                check_value(ecosystem, value, nodes)?;
            }
        }
        serde_json::Value::String(value) if value.len() > MAX_RELEASE_STRING_BYTES => {
            return Err(invalid(ecosystem, "JSON string exceeds bound"));
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn invalid(ecosystem: Ecosystem, detail: &str) -> Error {
    rejected(DependencyInsightsRejection::ReleasePayloadInvalid {
        ecosystem: ecosystem.name().to_owned(),
        detail: detail.to_owned(),
    })
}
