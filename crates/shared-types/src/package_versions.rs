mod python;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ops::Deref;

use semver::{BuildMetadata, Prerelease, Version};

use python::{PublicKey, PythonKey};
pub use python::{PythonSpecifiers, python_version};

const MAX_VERSION_PARTS: usize = 4;
const FLOATING_MARKER: char = '*';
const PROPERTY_MARKER: char = '$';

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PackageVersion {
    release: Version,
    revision: u64,
    python: Option<Box<PythonKey>>,
}

impl PackageVersion {
    fn public_key(&self) -> Cow<'_, PublicKey> {
        if let Some(python) = &self.python {
            return Cow::Borrowed(&python.public);
        }
        let release = &self.release;
        let numbers = [release.major, release.minor, release.patch, self.revision];
        let labelled = (!release.pre.is_empty()).then(|| python_version(&release.to_string()));
        match labelled.flatten().and_then(|version| version.python) {
            Some(python) => Cow::Owned(python.public),
            None => Cow::Owned(PublicKey::numbered(numbers)),
        }
    }

    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        if self.python.is_some() || other.python.is_some() {
            return self.public_key().cmp(&other.public_key());
        }
        let numbers = |version: &Self| {
            let release = &version.release;
            (release.major, release.minor, release.patch, version.revision)
        };
        numbers(self).cmp(&numbers(other)).then_with(|| self.release.pre.cmp(&other.release.pre))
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
        Self { release, revision: 0, python: None }
    }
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
    Some(PackageVersion { release, revision, python: None })
}

pub fn release_version(raw: &str) -> Option<PackageVersion> {
    let semantic = Version::parse(raw).ok().map(PackageVersion::from);
    semantic.or_else(|| encoded(raw, MAX_VERSION_PARTS)).or_else(|| python_version(raw))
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

fn bound(raw: &str, inclusive: bool) -> Option<Bound> {
    Some(Bound { version: nuget_version(raw)?, inclusive })
}

fn optional_bound(raw: &str, inclusive: bool) -> Option<Option<Bound>> {
    if raw.is_empty() { Some(None) } else { bound(raw, inclusive).map(Some) }
}

fn floating(raw: &str) -> Option<NugetRange> {
    if raw == "*" {
        return Some(NugetRange::default());
    }
    let prefix = raw.strip_suffix(".*")?;
    let mut parts =
        prefix.split('.').map(|part| part.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
    let floor = bound(prefix, true)?;
    let last = parts.last_mut()?;
    *last = last.checked_add(1)?;
    let next = parts.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
    Some(NugetRange { floor: Some(floor), ceiling: bound(&next, false) })
}

impl NugetRange {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.contains(PROPERTY_MARKER) {
            return None;
        }
        let Some(open) = raw.chars().next().filter(|first| matches!(first, '[' | '(')) else {
            return if raw.contains(FLOATING_MARKER) {
                floating(raw)
            } else {
                Some(Self { floor: Some(bound(raw, true)?), ceiling: None })
            };
        };
        let close = raw.chars().last().filter(|last| matches!(last, ']' | ')'))?;
        let inner = raw.get(1..raw.len() - 1)?;
        let (low, high) = (open == '[', close == ']');
        match inner.split_once(',') {
            Some((floor, ceiling)) => {
                let range = Self {
                    floor: optional_bound(floor.trim(), low)?,
                    ceiling: optional_bound(ceiling.trim(), high)?,
                };
                (range != Self::default()).then_some(range)
            }
            None if low && high => {
                let exact = bound(inner.trim(), true)?;
                Some(Self { floor: Some(exact.clone()), ceiling: Some(exact) })
            }
            None => None,
        }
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
