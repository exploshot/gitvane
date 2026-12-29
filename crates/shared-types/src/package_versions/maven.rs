use std::cmp::Ordering;

use semver::{BuildMetadata, Prerelease, Version};

use super::{NugetRange, PackageVersion, bracketed};

const QUALIFIERS: [&str; 7] = ["alpha", "beta", "milestone", "rc", "snapshot", "", "sp"];
const RELEASE_RANK: usize = 5;
const UNKNOWN_RANK: usize = 7;
const SHORT_QUALIFIERS: [(&str, &str); 3] = [("a", "alpha"), ("b", "beta"), ("m", "milestone")];
const ALIASES: [(&str, &str); 4] = [("ga", ""), ("final", ""), ("release", ""), ("cr", "rc")];
const SEMVER_PRE_LABEL: &str = "pre";
const DYNAMIC_MARKER: char = '+';
const RANGE_OPENERS: [char; 2] = ['[', '('];
const RANGE_CLOSERS: [char; 2] = [']', ')'];
const MAX_VERSION_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Item {
    Number(u64),
    Word(usize, String),
    List(Vec<Item>),
}

impl Item {
    fn is_null(&self) -> bool {
        match self {
            Self::Number(number) => *number == 0,
            Self::Word(rank, _) => *rank == RELEASE_RANK,
            Self::List(items) => items.is_empty(),
        }
    }

    fn against_null(&self) -> Ordering {
        match self {
            Self::Number(number) => number.cmp(&0),
            Self::Word(rank, _) => rank.cmp(&RELEASE_RANK),
            Self::List(items) => {
                items.iter().map(Self::against_null).fold(Ordering::Equal, Ordering::then)
            }
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.cmp(right),
            (Self::Number(_), _) => Ordering::Greater,
            (_, Self::Number(_)) => Ordering::Less,
            (Self::Word(left, first), Self::Word(right, second)) => {
                (left, first).cmp(&(right, second))
            }
            (Self::Word(..), Self::List(_)) => Ordering::Less,
            (Self::List(_), Self::Word(..)) => Ordering::Greater,
            (Self::List(left), Self::List(right)) => compare_lists(left, right),
        }
    }
}

fn compare_lists(left: &[Item], right: &[Item]) -> Ordering {
    (0..left.len().max(right.len()))
        .map(|at| match (left.get(at), right.get(at)) {
            (Some(first), Some(second)) => first.compare(second),
            (Some(first), None) => first.against_null(),
            (None, Some(second)) => second.against_null().reverse(),
            (None, None) => Ordering::Equal,
        })
        .fold(Ordering::Equal, Ordering::then)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct MavenKey(Vec<Item>);

impl Ord for MavenKey {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_lists(&self.0, &other.0)
    }
}

impl PartialOrd for MavenKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn word(written: &str, before_digit: bool) -> Item {
    let mut name = written;
    let tables: [&[(&str, &str)]; 2] =
        [if before_digit && written.len() == 1 { &SHORT_QUALIFIERS } else { &[] }, &ALIASES];
    for table in tables {
        if let Some((_, long)) = table.iter().find(|(short, _)| *short == name) {
            name = long;
        }
    }
    match QUALIFIERS.iter().position(|known| *known == name) {
        Some(rank) => Item::Word(rank, String::new()),
        None => Item::Word(UNKNOWN_RANK, name.to_owned()),
    }
}

fn item(digits: bool, written: &str) -> Option<Item> {
    if digits { written.parse().ok().map(Item::Number) } else { Some(word(written, false)) }
}

fn trimmed(mut items: Vec<Item>) -> Vec<Item> {
    let mut at = items.len();
    while at > 0 {
        at -= 1;
        if items.get(at).is_some_and(Item::is_null) {
            items.remove(at);
        } else if !matches!(items.get(at), Some(Item::List(_))) {
            break;
        }
    }
    items
}

fn items(lower: &str) -> Option<Vec<Item>> {
    let mut outer: Vec<Vec<Item>> = Vec::new();
    let mut current = Vec::new();
    let (mut start, mut digits) = (0, false);
    for (at, byte) in lower.bytes().enumerate() {
        if byte == b'.' || byte == b'-' {
            current.push(if at == start {
                Item::Number(0)
            } else {
                item(digits, &lower[start..at])?
            });
            start = at + 1;
            if byte == b'-' {
                outer.push(std::mem::take(&mut current));
            }
            continue;
        }
        let digit = byte.is_ascii_digit();
        if digit != digits && at > start {
            let done = &lower[start..at];
            current.push(if digit { word(done, true) } else { item(true, done)? });
            start = at;
            outer.push(std::mem::take(&mut current));
        }
        digits = digit;
    }
    if lower.len() > start {
        current.push(item(digits, &lower[start..])?);
    }
    let mut built = trimmed(current);
    for mut parent in outer.into_iter().rev() {
        if !built.is_empty() {
            parent.push(Item::List(built));
        }
        built = trimmed(parent);
    }
    Some(built)
}

fn prerelease(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Number(_) => false,
        Item::Word(rank, _) => *rank < RELEASE_RANK,
        Item::List(nested) => prerelease(nested),
    })
}

pub fn maven_version(raw: &str) -> Option<PackageVersion> {
    let allowed =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+');
    if raw.len() > MAX_VERSION_BYTES
        || !raw.bytes().all(allowed)
        || !raw.bytes().any(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let items = items(&raw.to_ascii_lowercase())?;
    let mut numbers = [0_u64; 3];
    let leading = items.iter().map_while(|item| match item {
        Item::Number(number) => Some(*number),
        Item::Word(..) | Item::List(_) => None,
    });
    for (slot, number) in numbers.iter_mut().zip(leading) {
        *slot = number;
    }
    let [major, minor, patch] = numbers;
    let pre = if prerelease(&items) {
        Prerelease::new(SEMVER_PRE_LABEL).ok()?
    } else {
        Prerelease::EMPTY
    };
    let release = Version { major, minor, patch, pre, build: BuildMetadata::EMPTY };
    let maven = Some(Box::new(MavenKey(items)));
    Some(PackageVersion { release, revision: 0, python: None, maven })
}

pub fn maven_exact(raw: &str) -> Option<&str> {
    let version = match raw.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        Some(inner) => inner.trim(),
        None if raw.starts_with(RANGE_OPENERS) || raw.ends_with(DYNAMIC_MARKER) => return None,
        None => raw,
    };
    maven_version(version).map(|_| version)
}

pub fn maven_coordinates(name: &str) -> Option<(&str, &str)> {
    let valid = |part: &str| {
        part.split('.').all(|element| !element.is_empty())
            && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    name.split_once(':').filter(|(group, artifact)| valid(group) && valid(artifact))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MavenRange {
    Preferred(PackageVersion),
    Intervals(Vec<NugetRange>),
}

impl MavenRange {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut rest = raw.trim();
        if !rest.starts_with(RANGE_OPENERS) {
            return maven_exact(rest).and_then(maven_version).map(Self::Preferred);
        }
        let mut intervals = Vec::new();
        while !rest.is_empty() {
            let (one, after) = rest.split_at_checked(rest.find(RANGE_CLOSERS)? + 1)?;
            intervals.push(bracketed(one, maven_version)?);
            rest = after.trim_start_matches([',', ' ']);
        }
        Some(Self::Intervals(intervals))
    }

    pub fn matches(&self, version: &PackageVersion) -> bool {
        match self {
            Self::Preferred(wanted) => {
                version.major == wanted.major && version.cmp_precedence(wanted).is_ge()
            }
            Self::Intervals(intervals) => intervals.iter().any(|range| range.matches(version)),
        }
    }
}
