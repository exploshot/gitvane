use std::collections::BTreeMap;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    Ecosystem, MAX_DEPENDENCY_VERSION_BYTES, ReleaseAvailability, ReleaseState,
};
use shared_types::license_within_cap;

use super::{ReleaseRequest, rejected};
use crate::json_bounds::{Budgets, Violation, check_depth, check_value};

pub const MAX_RELEASE_JSON_DEPTH: usize = 32;
pub const MAX_RELEASE_JSON_NODES: usize = 500_000;
const FUTURE_RELEASE_TOLERANCE_SECONDS: i64 = 3_600;
const MAX_RELEASE_RECORDS: usize = 20_000;
const INITIAL_SEMVER_COMPONENT: u64 = 0;
const SECONDS_PER_DAY: i64 = 86_400;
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
    #[serde(default)]
    license: Option<String>,
}

#[derive(Deserialize)]
struct NpmPayload {
    name: String,
    versions: UniqueVersions,
    #[serde(default)]
    time: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct NpmVersion {
    version: String,
    name: String,
    #[serde(default)]
    license: Option<serde_json::Value>,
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
    check_depth(bytes, RELEASE_JSON_BUDGETS.depth)
        .map_err(|violation| bounds_error(ecosystem, violation))?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| invalid(ecosystem, "invalid JSON"))?;
    check_value(&value, RELEASE_JSON_BUDGETS)
        .map_err(|violation| bounds_error(ecosystem, violation))?;
    let mut versions = Vec::new();
    let mut licenses = BTreeMap::new();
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
                if let Some(license) = record.license {
                    licenses.insert(version.clone(), license);
                }
                if !record.yanked && version.pre.is_empty() {
                    versions.push((version, record.created_at));
                }
            }
        }
        Ecosystem::Npm => {
            let mut payload: NpmPayload = serde_json::from_slice(bytes)
                .map_err(|_| invalid(ecosystem, "invalid npm metadata"))?;
            if payload.name != request.package().as_str() || payload.versions.0.is_empty() {
                return Err(invalid(ecosystem, "package identity or release population mismatch"));
            }
            for (key, record) in payload.versions.0 {
                if key != record.version || record.name != payload.name {
                    return Err(invalid(ecosystem, "release identity mismatch"));
                }
                let version = parse_version(ecosystem, &record.version)?;
                if let Some(serde_json::Value::String(license)) = record.license {
                    licenses.insert(version.clone(), license);
                }
                if version.pre.is_empty() {
                    versions.push((version, payload.time.remove(&key)));
                }
            }
        }
    }
    let Some(installed) = &request.installed else {
        return Ok(ReleaseAvailability::default());
    };
    let license = licenses
        .get(installed)
        .map(|license| {
            if license_within_cap(license) {
                Ok(license.clone())
            } else {
                Err(rejected(DependencyInsightsRejection::LicenseExpressionInvalid {
                    package: request.package().as_str().to_owned(),
                }))
            }
        })
        .transpose()?;
    let mut within = None;
    for (version, _) in &versions {
        if request.constraint.matches(version)? && within.is_none_or(|current| version > current) {
            within = Some(version);
        }
    }
    let latest = versions.iter().max_by(|left, right| left.0.cmp(&right.0));
    let mut release_days = BTreeMap::new();
    for (version, stamp) in &versions {
        if let Some(stamp) = stamp
            && (version >= installed || latest.is_some_and(|(top, _)| top == version))
        {
            release_days.insert(version.to_string(), release_day(ecosystem, stamp)?);
        }
    }
    match latest {
        Some((version, stamp)) => {
            let latest_release_day =
                stamp.as_deref().map(|stamp| release_day(ecosystem, stamp)).transpose()?;
            Ok(ReleaseAvailability {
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
                latest_release_day,
                release_days,
                license,
            })
        }
        None => Ok(ReleaseAvailability { state: ReleaseState::Known, ..Default::default() }),
    }
}

fn release_day(ecosystem: Ecosystem, timestamp: &str) -> Result<i64> {
    let instant = chrono::DateTime::parse_from_rfc3339(timestamp)
        .map_err(|_| invalid(ecosystem, "invalid release timestamp"))?;
    let now = chrono::Utc::now().timestamp();
    if instant.timestamp() > now + FUTURE_RELEASE_TOLERANCE_SECONDS {
        return Err(invalid(ecosystem, "release timestamp in the future"));
    }
    Ok(instant.timestamp().div_euclid(SECONDS_PER_DAY).min(now.div_euclid(SECONDS_PER_DAY)))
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
