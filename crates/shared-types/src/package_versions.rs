mod maven;
mod python;

use std::cmp::Ordering;
use std::ops::Deref;

use semver::{BuildMetadata, Prerelease, Version};

use maven::MavenKey;
pub use maven::{MavenRange, maven_coordinates, maven_exact, maven_version};
use python::{PublicKey, PythonKey};
pub use python::{PythonSpecifiers, python_version};

const MAX_VERSION_PARTS: usize = 4;
const GO_VERSION_PARTS: usize = 3;
const FLOATING_MARKER: char = '*';
const PROPERTY_MARKER: char = '$';

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PackageVersion {
    release: Version,
    revision: u64,
    python: Option<Box<PythonKey>>,
    maven: Option<Box<MavenKey>>,
}

impl PackageVersion {
    pub fn continues(&self, minimum: &Self) -> bool {
        self.major == minimum.major && self.cmp_precedence(minimum).is_ge()
    }

    fn public_key(&self) -> Option<&PublicKey> {
        self.python.as_deref().map(|key| &key.public)
    }

    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        let numbers = |version: &Self| {
            let release = &version.release;
            (release.major, release.minor, release.patch, version.revision)
        };
        self.maven
            .cmp(&other.maven)
            .then_with(|| self.public_key().cmp(&other.public_key()))
            .then_with(|| numbers(self).cmp(&numbers(other)))
            .then_with(|| self.release.pre.cmp(&other.release.pre))
    }
}

impl Ord for PackageVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cmp_precedence(other)
            .then_with(|| self.python.cmp(&other.python))
            .then_with(|| self.release.build.cmp(&other.release.build))
    }
}

impl PartialOrd for PackageVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Deref for PackageVersion {
    type Target = Version;

    fn deref(&self) -> &Version {
        &self.release
    }
}

impl From<Version> for PackageVersion {
    fn from(release: Version) -> Self {
        Self { release, revision: 0, python: None, maven: None }
    }
}

const SEMVER_PRE_LABEL: &str = "pre";

fn assembled(parts: impl IntoIterator<Item = u64>, prerelease: bool) -> Option<PackageVersion> {
    let mut numbers = [0_u64; 3];
    for (slot, part) in numbers.iter_mut().zip(parts) {
        *slot = part;
    }
    let [major, minor, patch] = numbers;
    let pre = if prerelease { Prerelease::new(SEMVER_PRE_LABEL).ok()? } else { Prerelease::EMPTY };
    Some(Version { major, minor, patch, pre, build: BuildMetadata::EMPTY }.into())
}

fn encoded(raw: &str, minimum_parts: usize) -> Option<PackageVersion> {
    let core = raw.split_once('+').map_or(raw, |(core, _)| core);
    let (numbers, label) = match core.split_once('-') {
        Some((numbers, label)) if !label.is_empty() => (numbers, label),
        Some(_) => return None,
        None => (core, ""),
    };
    let mut parts = [0_u64; MAX_VERSION_PARTS];
    let mut count = 0;
    for (index, part) in numbers.split('.').enumerate() {
        let slot = parts.get_mut(index)?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse::<u64>().ok()?;
        count = index + 1;
    }
    if count < minimum_parts {
        return None;
    }
    let [major, minor, patch, revision] = parts;
    let pre = Prerelease::new(label).ok()?;
    let release = Version { major, minor, patch, pre, build: BuildMetadata::EMPTY };
    Some(PackageVersion { release, revision, python: None, maven: None })
}

pub fn release_version(raw: &str) -> Option<PackageVersion> {
    let semantic = Version::parse(raw).ok().map(PackageVersion::from);
    semantic.or_else(|| encoded(raw, MAX_VERSION_PARTS))
}

pub fn go_version(raw: &str) -> Option<PackageVersion> {
    let bare = raw.trim_start_matches('v');
    let semantic = Version::parse(bare).ok().map(PackageVersion::from);
    semantic.or_else(|| encoded(bare, GO_VERSION_PARTS))
}

pub fn plain_version(raw: &str) -> Option<PackageVersion> {
    let semantic = Version::parse(raw).ok().map(PackageVersion::from);
    semantic.or_else(|| encoded(raw, 1))
}

pub fn nuget_version(raw: &str) -> Option<PackageVersion> {
    encoded(&raw.to_ascii_lowercase(), 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Bound {
    version: PackageVersion,
    inclusive: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NugetRange {
    floor: Option<Bound>,
    ceiling: Option<Bound>,
}

type Parser = fn(&str) -> Option<PackageVersion>;

fn bound(raw: &str, inclusive: bool, parse: Parser) -> Option<Bound> {
    Some(Bound { version: parse(raw)?, inclusive })
}

fn optional_bound(raw: &str, inclusive: bool, parse: Parser) -> Option<Option<Bound>> {
    if raw.is_empty() { Some(None) } else { bound(raw, inclusive, parse).map(Some) }
}

fn bracketed(raw: &str, parse: Parser) -> Option<NugetRange> {
    let open = raw.chars().next().filter(|first| matches!(first, '[' | '('))?;
    let close = raw.chars().last().filter(|last| matches!(last, ']' | ')'))?;
    let inner = raw.get(1..raw.len() - 1)?;
    let (low, high) = (open == '[', close == ']');
    match inner.split_once(',') {
        Some((floor, ceiling)) => {
            let range = NugetRange {
                floor: optional_bound(floor.trim(), low, parse)?,
                ceiling: optional_bound(ceiling.trim(), high, parse)?,
            };
            (range != NugetRange::default()).then_some(range)
        }
        None if low && high => {
            let exact = bound(inner.trim(), true, parse)?;
            Some(NugetRange { floor: Some(exact.clone()), ceiling: Some(exact) })
        }
        None => None,
    }
}

fn floating(raw: &str) -> Option<NugetRange> {
    if raw == "*" {
        return Some(NugetRange::default());
    }
    let prefix = raw.strip_suffix(".*")?;
    let mut parts =
        prefix.split('.').map(|part| part.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
    let floor = bound(prefix, true, nuget_version)?;
    let last = parts.last_mut()?;
    *last = last.checked_add(1)?;
    let next = parts.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
    Some(NugetRange { floor: Some(floor), ceiling: bound(&next, false, nuget_version) })
}

impl NugetRange {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.contains(PROPERTY_MARKER) {
            return None;
        }
        if raw.starts_with(['[', '(']) {
            return bracketed(raw, nuget_version);
        }
        if raw.contains(FLOATING_MARKER) {
            return floating(raw);
        }
        Some(Self { floor: Some(bound(raw, true, nuget_version)?), ceiling: None })
    }

    pub fn is_exact(&self) -> bool {
        self.floor.is_some() && self.floor == self.ceiling
    }

    pub fn matches(&self, version: &PackageVersion) -> bool {
        let within = |bound: &Bound, beyond: Ordering| {
            let ordering = version.cmp_precedence(&bound.version);
            ordering == beyond || (bound.inclusive && ordering.is_eq())
        };
        self.floor.as_ref().is_none_or(|floor| within(floor, Ordering::Greater))
            && self.ceiling.as_ref().is_none_or(|ceiling| within(ceiling, Ordering::Less))
    }
}
