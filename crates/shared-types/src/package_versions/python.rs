use semver::{BuildMetadata, Prerelease, Version};

use super::{Bound, NugetRange, PackageVersion};

const PRE_LABELS: [(&str, Phase); 8] = [
    ("alpha", Phase::Alpha),
    ("beta", Phase::Beta),
    ("preview", Phase::Candidate),
    ("pre", Phase::Candidate),
    ("rc", Phase::Candidate),
    ("a", Phase::Alpha),
    ("b", Phase::Beta),
    ("c", Phase::Candidate),
];
const POST_LABELS: [&str; 3] = ["post", "rev", "r"];
const DEV_LABEL: [&str; 1] = ["dev"];
const SEPARATORS: [char; 3] = ['-', '_', '.'];
const SEMVER_PRE_LABEL: &str = "pre";
const NO_DEV: u64 = u64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Phase {
    DevOnly,
    Alpha,
    Beta,
    Candidate,
    Final,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum LocalPart {
    Text(String),
    Number(u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct PublicKey {
    epoch: u64,
    release: Vec<u64>,
    phase: Phase,
    phase_number: u64,
    post: Option<u64>,
    dev: u64,
}

impl PublicKey {
    fn new(epoch: u64, release: &[u64]) -> Self {
        let mut release = release.to_vec();
        while release.last() == Some(&0) {
            release.pop();
        }
        Self { epoch, release, phase: Phase::Final, phase_number: 0, post: None, dev: NO_DEV }
    }

    pub(super) fn numbered(numbers: [u64; 4]) -> Self {
        Self::new(0, &numbers)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct PythonKey {
    pub(super) public: PublicKey,
    local: Vec<LocalPart>,
}

struct Cursor<'a>(&'a str);

impl Cursor<'_> {
    fn eat(&mut self, prefix: &str) -> bool {
        match self.0.strip_prefix(prefix) {
            Some(rest) => {
                self.0 = rest;
                true
            }
            None => false,
        }
    }

    fn separator(&mut self) {
        if let Some(rest) = self.0.strip_prefix(SEPARATORS) {
            self.0 = rest;
        }
    }

    fn at_digit(&self) -> bool {
        self.0.starts_with(|first: char| first.is_ascii_digit())
    }

    fn number(&mut self) -> Option<u64> {
        let digits = self.0.split(|next: char| !next.is_ascii_digit()).next()?;
        let number = digits.parse().ok()?;
        self.0 = self.0.get(digits.len()..)?;
        Some(number)
    }

    fn implicit_number(&mut self) -> Option<u64> {
        self.separator();
        if self.at_digit() { self.number() } else { Some(0) }
    }

    fn label(&mut self, labels: &[&str]) -> Option<usize> {
        let before = self.0;
        self.separator();
        let found = labels.iter().position(|label| self.eat(label));
        if found.is_none() {
            self.0 = before;
        }
        found
    }
}

struct Parsed {
    epoch: u64,
    release: Vec<u64>,
    pre: Option<(Phase, u64)>,
    post: Option<u64>,
    dev: Option<u64>,
    local: Vec<LocalPart>,
}

fn parsed(raw: &str) -> Option<Parsed> {
    let lowercase = raw.trim().to_ascii_lowercase();
    let (public, local) = match lowercase.split_once('+') {
        Some((public, local)) => (public, Some(local)),
        None => (lowercase.as_str(), None),
    };
    let local = match local {
        Some(local) => local
            .split(SEPARATORS)
            .map(|part| {
                if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
                    return None;
                }
                if part.bytes().all(|byte| byte.is_ascii_digit()) {
                    part.parse().ok().map(LocalPart::Number)
                } else {
                    Some(LocalPart::Text(part.to_owned()))
                }
            })
            .collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
    };
    let public = public.trim_start_matches('v');
    let (epoch, rest) = match public.split_once('!') {
        Some((epoch, rest)) => (epoch.parse().ok()?, rest),
        None => (0, public),
    };
    let mut cursor = Cursor(rest);
    let mut release = vec![cursor.number()?];
    while cursor.0.strip_prefix('.').is_some_and(|next| Cursor(next).at_digit()) {
        cursor.eat(".");
        release.push(cursor.number()?);
    }
    let labels = PRE_LABELS.map(|(label, _)| label);
    let pre = match cursor.label(&labels) {
        Some(at) => Some((PRE_LABELS.get(at)?.1, cursor.implicit_number()?)),
        None => None,
    };
    let post = if cursor.0.strip_prefix('-').is_some_and(|next| Cursor(next).at_digit()) {
        cursor.eat("-");
        Some(cursor.number()?)
    } else {
        match cursor.label(&POST_LABELS) {
            Some(_) => Some(cursor.implicit_number()?),
            None => None,
        }
    };
    let dev = match cursor.label(&DEV_LABEL) {
        Some(_) => Some(cursor.implicit_number()?),
        None => None,
    };
    cursor.0.is_empty().then_some(Parsed { epoch, release, pre, post, dev, local })
}

fn built(key: PythonKey) -> Option<PackageVersion> {
    let mut numbers = [0_u64; 3];
    for (slot, part) in numbers.iter_mut().zip(&key.public.release) {
        *slot = *part;
    }
    let [major, minor, patch] = numbers;
    let prerelease = key.public.phase != Phase::Final || key.public.dev != NO_DEV;
    let pre = if prerelease { Prerelease::new(SEMVER_PRE_LABEL).ok()? } else { Prerelease::EMPTY };
    let release = Version { major, minor, patch, pre, build: BuildMetadata::EMPTY };
    Some(PackageVersion { release, revision: 0, python: Some(Box::new(key)) })
}

pub fn python_version(raw: &str) -> Option<PackageVersion> {
    let Parsed { epoch, release, pre, post, dev, local } = parsed(raw)?;
    let mut public = PublicKey::new(epoch, &release);
    (public.phase, public.phase_number) = match pre {
        Some(pre) => pre,
        None if post.is_none() && dev.is_some() => (Phase::DevOnly, 0),
        None => (Phase::Final, 0),
    };
    public.post = post;
    if let Some(dev) = dev {
        public.dev = dev;
    }
    built(PythonKey { public, local })
}

fn earliest(epoch: u64, release: &[u64]) -> Option<PackageVersion> {
    let mut public = PublicKey::new(epoch, release);
    (public.phase, public.dev) = (Phase::DevOnly, 0);
    built(PythonKey { public, local: Vec::new() })
}

fn past_posts(epoch: u64, release: &[u64]) -> Option<PackageVersion> {
    let mut public = PublicKey::new(epoch, release);
    public.post = Some(u64::MAX);
    built(PythonKey { public, local: Vec::new() })
}

fn next_after(epoch: u64, release: &[u64], index: usize) -> Option<PackageVersion> {
    let mut upper = release.get(..=index)?.to_vec();
    let last = upper.last_mut()?;
    *last = last.checked_add(1)?;
    earliest(epoch, &upper)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Clause {
    range: NugetRange,
    excluded: bool,
}

fn clause(
    floor: Option<(PackageVersion, bool)>,
    ceiling: Option<(PackageVersion, bool)>,
) -> Clause {
    let bound = |(version, inclusive)| Bound { version, inclusive };
    Clause {
        range: NugetRange { floor: floor.map(bound), ceiling: ceiling.map(bound) },
        excluded: false,
    }
}

fn parse_clause(raw: &str) -> Option<Clause> {
    const OPERATORS: [&str; 10] = ["~=", "==", "!=", "<=", ">=", "<", ">", "^", "~", ""];
    let (operator, written) =
        OPERATORS.iter().find_map(|operator| Some((*operator, raw.strip_prefix(operator)?)))?;
    let written = written.trim();
    let (written, prefix) = match written.strip_suffix(".*") {
        Some(prefix) => (prefix, true),
        None => (written, false),
    };
    if prefix && !matches!(operator, "==" | "!=" | "") {
        return None;
    }
    let Parsed { epoch, release, pre, post, dev, .. } = parsed(written)?;
    let version = python_version(written)?;
    let last = release.len().checked_sub(1)?;
    let at_least = Some((version.clone(), true));
    Some(match operator {
        "==" | "!=" | "" => {
            let mut equal = if prefix {
                let floor = Some((earliest(epoch, &release)?, true));
                clause(floor, Some((next_after(epoch, &release, last)?, false)))
            } else {
                clause(at_least.clone(), at_least)
            };
            equal.excluded = operator == "!=";
            equal
        }
        "~=" => clause(at_least, Some((next_after(epoch, &release, last.checked_sub(1)?)?, false))),
        "^" => {
            let index = release.iter().take(last).take_while(|part| **part == 0).count();
            clause(at_least, Some((next_after(epoch, &release, index)?, false)))
        }
        "~" => clause(at_least, Some((next_after(epoch, &release, last.min(1))?, false))),
        ">=" => clause(at_least, None),
        "<=" => clause(None, at_least),
        "<" if pre.is_none() && post.is_none() && dev.is_none() => {
            clause(None, Some((earliest(epoch, &release)?, false)))
        }
        "<" => clause(None, Some((version, false))),
        ">" if post.is_none() && dev.is_none() && pre.is_none() => {
            clause(Some((past_posts(epoch, &release)?, false)), None)
        }
        ">" => clause(Some((version, false)), None),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonSpecifiers {
    clauses: Vec<Clause>,
    pinned: Option<String>,
}

impl PythonSpecifiers {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut clauses = Vec::new();
        let mut pinned = None;
        for part in raw.split(',').map(str::trim) {
            if part.is_empty() || part == "*" {
                continue;
            }
            clauses.push(parse_clause(part)?);
            let exact = match part.strip_prefix("==") {
                Some(exact) => Some(exact.trim()),
                None => part.starts_with(|first: char| first.is_ascii_digit()).then_some(part),
            };
            if let Some(exact) = exact.filter(|exact| !exact.ends_with('*')) {
                pinned = Some(exact.to_owned());
            }
        }
        Some(Self { clauses, pinned })
    }

    pub fn pinned(&self) -> Option<&str> {
        self.pinned.as_deref()
    }

    pub fn matches(&self, version: &PackageVersion) -> bool {
        self.clauses.iter().all(|clause| clause.range.matches(version) != clause.excluded)
    }
}
