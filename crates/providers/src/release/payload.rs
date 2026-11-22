use std::collections::BTreeMap;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    Ecosystem, MAX_DEPENDENCY_VERSION_BYTES, RegistryReleases, ReleaseAvailability, ReleaseState,
};

use super::{ReleaseRequest, rejected};
use crate::json_bounds::{Budgets, Violation, check_depth, check_value};

pub const MAX_RELEASE_JSON_DEPTH: usize = 32;
pub const MAX_RELEASE_JSON_NODES: usize = 500_000;
pub const MAX_RELEASE_RECORDS: usize = 20_000;
const INITIAL_SEMVER_COMPONENT: u64 = 0;
const MAX_RELEASE_STRING_BYTES: usize = 1024 * 1024;
const RELEASE_JSON_BUDGETS: Budgets = Budgets {
    depth: MAX_RELEASE_JSON_DEPTH,
    nodes: MAX_RELEASE_JSON_NODES,
    collection: MAX_RELEASE_RECORDS,
    string: MAX_RELEASE_STRING_BYTES,
};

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
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct NpmPayload {
    name: String,
    versions: UniqueVersions,
    time: Option<BTreeMap<String, String>>,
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

pub(super) fn parse(request: &ReleaseRequest, bytes: &[u8]) -> Result<RegistryReleases> {
    let ecosystem = request.ecosystem();
    check_depth(bytes, RELEASE_JSON_BUDGETS.depth)
        .map_err(|violation| bounds_error(ecosystem, violation))?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| invalid(ecosystem, "invalid JSON"))?;
    check_value(&value, RELEASE_JSON_BUDGETS)
        .map_err(|violation| bounds_error(ecosystem, violation))?;
    let mut versions = Vec::new();
    let mut published = BTreeMap::new();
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
                    if let Some(date) = &record.created_at {
                        published
                            .insert(version.to_string(), normalize_timestamp(ecosystem, date)?);
                    }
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
                    if let Some(date) = payload.time.as_ref().and_then(|time| time.get(&key)) {
                        published
                            .insert(version.to_string(), normalize_timestamp(ecosystem, date)?);
                    }
                    versions.push(version);
                }
            }
        }
    }
    let Some(installed) = &request.installed else {
        return Ok(RegistryReleases::default());
    };
    let mut within = None;
    for version in &versions {
        if request.constraint.matches(version)? && within.is_none_or(|current| version > current) {
            within = Some(version);
        }
    }
    let latest = versions.iter().max();
    let availability = match latest {
        Some(version) => ReleaseAvailability {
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
        },
        None => ReleaseAvailability::default(),
    };
    Ok(RegistryReleases { availability, published })
}

fn normalize_timestamp(ecosystem: Ecosystem, value: &str) -> Result<String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|time| time.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .map_err(|_| invalid(ecosystem, "invalid release timestamp"))
}

pub(super) fn parse_version(ecosystem: Ecosystem, value: &str) -> Result<semver::Version> {
    if value.len() > MAX_DEPENDENCY_VERSION_BYTES {
        return Err(invalid(ecosystem, "version exceeds bound"));
    }
    semver::Version::parse(value).map_err(|_| invalid(ecosystem, "invalid release version"))
}

fn bounds_error(ecosystem: Ecosystem, violation: Violation) -> Error {
    let detail = match violation {
        Violation::Depth => "JSON depth exceeds bound",
        Violation::Nesting => "invalid JSON depth",
        Violation::Nodes => "JSON nodes exceed bound",
        Violation::Collection => "JSON records exceed bound",
        Violation::Key => "JSON key exceeds bound",
        Violation::String => "JSON string exceeds bound",
    };
    invalid(ecosystem, detail)
}

pub(super) fn invalid(ecosystem: Ecosystem, detail: &str) -> Error {
    rejected(DependencyInsightsRejection::ReleasePayloadInvalid {
        ecosystem: ecosystem.name().to_owned(),
        detail: detail.to_owned(),
    })
}
