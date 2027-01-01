use std::collections::{BTreeMap, BTreeSet, HashMap};

use regex::Regex;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::{MAX_USAGE_TEXT_BYTES, UsageKind};
use shared_types::dependency_insights::{DependencyIdentity, Ecosystem};

const RUST_EXTENSIONS: [&str; 1] = ["rs"];
const SCRIPT_EXTENSIONS: [&str; 10] =
    ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte"];
const DOTNET_EXTENSIONS: [&str; 3] = ["cs", "fs", "vb"];
const PYTHON_EXTENSIONS: [&str; 1] = ["py"];
const GO_EXTENSIONS: [&str; 1] = ["go"];
const EXCLUDED_DIRECTORIES: [&str; 3] = ["target", "node_modules", "vendor"];
const RUST_IMPORT_PREFIXES: [&str; 2] = ["use ", "extern crate"];
const REEXPORT_PREFIX: &str = "pub use";
const EXPORT_PREFIX: &str = "export";
const REQUIRE_CALL: &str = "require(";
const USAGES_NOT_READ: &str = "usages are not read for this package system";
const PATTERN_INVALID: &str = "usage pattern does not compile";
const SCOPE_MARKER: char = '@';
const PATH_SEPARATOR: char = '/';
const QUOTES: [char; 2] = ['\'', '"'];

pub struct UsageMatcher {
    ecosystem: Ecosystem,
    compiled: Regex,
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::UsageQueryInvalid { detail: detail.to_owned() },
    }
}

pub struct UsageHit {
    pub path: String,
    pub line: usize,
    pub column: u32,
    pub kind: UsageKind,
    pub text: String,
}

type DeclaredVersions = HashMap<String, Vec<Option<String>>>;

#[derive(Default)]
pub struct Declarations(BTreeMap<(Ecosystem, String), DeclaredVersions>);

impl Declarations {
    pub fn add(&mut self, identity: &DependencyIdentity, version: Option<&str>) {
        self.0
            .entry((identity.ecosystem, directory(&identity.manifest_path).to_owned()))
            .or_default()
            .entry(usage_token(identity))
            .or_default()
            .push(version.map(str::to_owned));
    }

    pub fn version_of(&self, identity: &DependencyIdentity) -> Option<&str> {
        let key = (identity.ecosystem, directory(&identity.manifest_path).to_owned());
        self.0.get(&key)?.get(&usage_token(identity))?.iter().find_map(Option::as_deref)
    }

    pub fn excludes(
        &self,
        identity: &DependencyIdentity,
        version: Option<&str>,
        within: impl Fn(&str) -> bool,
    ) -> bool {
        let token = usage_token(identity);
        self.by_manifest(identity.ecosystem, &token)
            && !self.0.keys().any(|(ecosystem, owner)| {
                *ecosystem == identity.ecosystem
                    && within(owner)
                    && self.resolves(*ecosystem, owner, &token, version)
            })
    }

    pub fn version_unclear(&self, identity: &DependencyIdentity) -> bool {
        let token = usage_token(identity);
        let versions = self.versions(identity.ecosystem, &token);
        !owned_by_manifest(identity.ecosystem)
            && versions.len() > 1
            && (versions.contains(&None)
                || self.declared(identity.ecosystem, &token).any(|declared| {
                    declared.iter().any(|version| Some(version) != declared.first())
                }))
    }

    fn declared<'a>(
        &'a self,
        ecosystem: Ecosystem,
        token: &'a str,
    ) -> impl Iterator<Item = &'a Vec<Option<String>>> {
        self.0
            .iter()
            .filter(move |((known, _), _)| *known == ecosystem)
            .filter_map(move |(_, tokens)| tokens.get(token))
    }

    fn versions<'a>(
        &'a self,
        ecosystem: Ecosystem,
        token: &'a str,
    ) -> BTreeSet<&'a Option<String>> {
        self.declared(ecosystem, token).flatten().collect()
    }

    fn by_manifest(&self, ecosystem: Ecosystem, token: &str) -> bool {
        owned_by_manifest(ecosystem) || self.versions(ecosystem, token).len() > 1
    }

    fn resolves(
        &self,
        ecosystem: Ecosystem,
        owner: &str,
        token: &str,
        version: Option<&str>,
    ) -> bool {
        !self.by_manifest(ecosystem, token)
            || self
                .0
                .get(&(ecosystem, owner.to_owned()))
                .and_then(|tokens| tokens.get(token))
                .is_some_and(|declared| {
                    declared.iter().any(|own| {
                        version.is_none_or(|wanted| own.as_deref().is_none_or(|own| own == wanted))
                    })
                })
    }

    fn owner(&self, ecosystem: Ecosystem, token: &str, path: &str) -> Option<&str> {
        if !self.by_manifest(ecosystem, token) {
            return Some("");
        }
        let above = self.0.iter().filter(|((known, owner), _)| {
            *known == ecosystem
                && (owner.is_empty()
                    || path
                        .strip_prefix(owner.as_str())
                        .is_some_and(|rest| rest.starts_with(PATH_SEPARATOR)))
        });
        let nearest = match ecosystem {
            Ecosystem::CratesIo => above
                .max_by_key(|((_, owner), _)| owner.len())
                .filter(|(_, tokens)| tokens.contains_key(token)),
            _ => above
                .filter(|(_, tokens)| tokens.contains_key(token))
                .max_by_key(|((_, owner), _)| owner.len()),
        };
        nearest.map(|((_, owner), _)| owner.as_str())
    }
}

fn owned_by_manifest(ecosystem: Ecosystem) -> bool {
    matches!(ecosystem, Ecosystem::CratesIo | Ecosystem::Npm)
}

fn directory(manifest: &str) -> &str {
    match manifest.rsplit_once(PATH_SEPARATOR) {
        Some((directory, _)) => directory,
        None => "",
    }
}

#[derive(Default)]
struct Bucket {
    hits: Vec<UsageHit>,
    over_cap: bool,
}

#[derive(Default)]
pub struct UsageIndex {
    slots: BTreeMap<Ecosystem, HashMap<String, usize>>,
    matchers: Vec<UsageMatcher>,
    found: Vec<BTreeMap<String, Bucket>>,
    unmatchable: BTreeMap<(Ecosystem, String), Error>,
    declarations: Option<Declarations>,
    cap: usize,
}

impl UsageIndex {
    pub fn new<'a>(
        identities: impl IntoIterator<Item = &'a DependencyIdentity>,
        cap: usize,
    ) -> Self {
        let mut index = Self { cap, ..Self::default() };
        for identity in identities {
            let token = usage_token(identity);
            if index.slots.get(&identity.ecosystem).is_some_and(|slots| slots.contains_key(&token))
            {
                continue;
            }
            match UsageMatcher::new(identity) {
                Ok(matcher) => index.insert(identity.ecosystem, token, matcher),
                Err(error) => {
                    index.unmatchable.insert((identity.ecosystem, token), error);
                }
            }
        }
        index
    }

    pub fn declared_by(self, declarations: Declarations) -> Self {
        Self { declarations: Some(declarations), ..self }
    }

    fn insert(&mut self, ecosystem: Ecosystem, token: String, matcher: UsageMatcher) {
        let next = self.matchers.len();
        self.slots.entry(ecosystem).or_default().insert(token, next);
        self.matchers.push(matcher);
        self.found.push(BTreeMap::new());
    }

    pub fn selector(&self) -> impl Fn(&str) -> bool + use<> {
        let ecosystems: Vec<Ecosystem> = self.slots.keys().copied().collect();
        move |path| ecosystems.iter().any(|ecosystem| wanted_path(*ecosystem, path))
    }

    pub fn visit(&mut self, path: &str, content: &[u8]) {
        let Some((ecosystem, slots)) =
            self.slots.iter().find(|(ecosystem, _)| wanted_path(**ecosystem, path))
        else {
            return;
        };
        let text = String::from_utf8_lossy(content);
        for (number, line) in text.split('\n').enumerate() {
            let mut candidates: Vec<(usize, &str)> = line_tokens(*ecosystem, line)
                .filter_map(|token| slots.get(token).map(|slot| (*slot, token)))
                .collect();
            candidates.sort_unstable();
            candidates.dedup_by_key(|(slot, _)| *slot);
            for (slot, token) in candidates {
                let owner = match &self.declarations {
                    Some(declarations) => declarations.owner(*ecosystem, token, path),
                    None => Some(""),
                };
                let Some(owner) = owner else { continue };
                let Some((column, kind, text)) = self.matchers[slot].classify(line) else {
                    continue;
                };
                let bucket = self.found[slot].entry(owner.to_owned()).or_default();
                if bucket.hits.len() >= self.cap {
                    bucket.over_cap = true;
                    continue;
                }
                bucket.hits.push(UsageHit {
                    path: path.to_owned(),
                    line: number + 1,
                    column,
                    kind,
                    text,
                });
            }
        }
    }

    pub fn unmatchable(&self, identity: &DependencyIdentity) -> Option<&Error> {
        self.unmatchable.get(&(identity.ecosystem, usage_token(identity)))
    }

    pub fn usages(
        &self,
        identity: &DependencyIdentity,
        version: Option<&str>,
    ) -> Option<(Vec<&UsageHit>, bool)> {
        let token = usage_token(identity);
        let slot = *self.slots.get(&identity.ecosystem)?.get(&token)?;
        let mut hits = Vec::new();
        let mut over_cap = false;
        for (owner, bucket) in &self.found[slot] {
            if self.declarations.as_ref().is_some_and(|declarations| {
                !declarations.resolves(identity.ecosystem, owner, &token, version)
            }) {
                continue;
            }
            over_cap |= bucket.over_cap;
            hits.extend(&bucket.hits);
        }
        hits.sort_by(|left, right| (&left.path, left.line).cmp(&(&right.path, right.line)));
        Some((hits, over_cap))
    }
}

fn usage_token(identity: &DependencyIdentity) -> String {
    match identity.ecosystem {
        Ecosystem::CratesIo => identity.name.replace('-', "_"),
        Ecosystem::PyPi => Ecosystem::PyPi.package_key(&identity.name).replace('-', "_"),
        Ecosystem::Npm
        | Ecosystem::NuGet
        | Ecosystem::Go
        | Ecosystem::Maven
        | Ecosystem::Conan
        | Ecosystem::Vcpkg
        | Ecosystem::Other => identity.name.clone(),
    }
}

fn line_tokens(ecosystem: Ecosystem, line: &str) -> Box<dyn Iterator<Item = &str> + '_> {
    match ecosystem {
        Ecosystem::CratesIo | Ecosystem::PyPi => Box::new(
            line.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
                .filter(|token| !token.is_empty()),
        ),
        Ecosystem::Npm => {
            let quotes: Vec<usize> = line.match_indices(QUOTES).map(|(at, _)| at).collect();
            Box::new(
                (1..quotes.len())
                    .map(move |pair| package_root(&line[quotes[pair - 1] + 1..quotes[pair]])),
            )
        }
        Ecosystem::NuGet => Box::new(
            line.split(|character: char| {
                !(character.is_ascii_alphanumeric() || matches!(character, '_' | '.'))
            })
            .flat_map(|token| prefixes(token, '.')),
        ),
        Ecosystem::Go => {
            Box::new(line.split('"').skip(1).step_by(2).flat_map(|path| prefixes(path, '/')))
        }
        Ecosystem::Maven | Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => {
            Box::new(std::iter::empty())
        }
    }
}

fn prefixes(token: &str, separator: char) -> impl Iterator<Item = &str> {
    token.match_indices(separator).map(move |(at, _)| &token[..at]).chain([token])
}

fn package_root(specifier: &str) -> &str {
    let segments = if specifier.starts_with(SCOPE_MARKER) { 2 } else { 1 };
    match specifier.match_indices(PATH_SEPARATOR).nth(segments - 1) {
        Some((at, _)) => &specifier[..at],
        None => specifier,
    }
}

fn wanted_path(ecosystem: Ecosystem, path: &str) -> bool {
    let extensions: &[&str] = match ecosystem {
        Ecosystem::CratesIo => &RUST_EXTENSIONS,
        Ecosystem::Npm => &SCRIPT_EXTENSIONS,
        Ecosystem::NuGet => &DOTNET_EXTENSIONS,
        Ecosystem::PyPi => &PYTHON_EXTENSIONS,
        Ecosystem::Go => &GO_EXTENSIONS,
        Ecosystem::Maven | Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => &[],
    };
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| extensions.contains(&extension))
        && !path.split('/').any(|part| EXCLUDED_DIRECTORIES.contains(&part))
}

impl UsageMatcher {
    pub fn new(identity: &DependencyIdentity) -> Result<Self> {
        let pattern = match identity.ecosystem {
            Ecosystem::CratesIo => {
                let library = regex::escape(&usage_token(identity));
                format!(
                    r"(?:(?-u:\b)(?:use|extern[ \t]+crate)[ \t]+{library}(?-u:\b)|(?:^|[^A-Za-z0-9_:]){library}::)"
                )
            }
            Ecosystem::Npm => {
                let package = regex::escape(&identity.name);
                format!(
                    r#"(?:(?-u:\b)from[ \t]*|(?-u:\b)require\([ \t]*|(?-u:\b)import\([ \t]*|(?-u:\b)import[ \t]+)['"]{package}(?:/[^'"]*)?['"]"#
                )
            }
            Ecosystem::PyPi => {
                let module = regex::escape(&usage_token(identity));
                format!(
                    r"^[ \t]*(?:import|from)[ \t]+{module}(?:\.|[ \t]*,|[ \t\r]*$|[ \t]+(?:as|import)(?-u:\b))"
                )
            }
            Ecosystem::NuGet => {
                let namespace = regex::escape(&identity.name);
                format!(
                    r"^[ \t]*(?:global[ \t]+)?(?:using|open|Imports)[ \t]+(?:static[ \t]+)?(?:[A-Za-z0-9_]+[ \t]*=[ \t]*)?{namespace}(?:\.|[ \t]*;|[ \t\r]*$)"
                )
            }
            Ecosystem::Go => {
                let module = regex::escape(&identity.name);
                format!(r#"^[ \t]*(?:import[ \t]+)?(?:[A-Za-z0-9_.]+[ \t]+)?"{module}(?:/[^"]*)?""#)
            }
            Ecosystem::Maven | Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => {
                return Err(invalid(USAGES_NOT_READ));
            }
        };
        let compiled = Regex::new(&pattern).map_err(|_| invalid(PATTERN_INVALID))?;
        Ok(Self { ecosystem: identity.ecosystem, compiled })
    }

    pub fn classify(&self, line_text: &str) -> Option<(u32, UsageKind, String)> {
        let found = self.compiled.find(line_text)?;
        let column = u32::try_from(found.start()).ok()?.checked_add(1)?;
        let trimmed = line_text.trim_start();
        let kind = match self.ecosystem {
            Ecosystem::CratesIo if trimmed.starts_with(REEXPORT_PREFIX) => UsageKind::Reexport,
            Ecosystem::CratesIo
                if RUST_IMPORT_PREFIXES.iter().any(|prefix| trimmed.starts_with(prefix)) =>
            {
                UsageKind::Import
            }
            Ecosystem::CratesIo => UsageKind::Path,
            Ecosystem::Npm if trimmed.starts_with(EXPORT_PREFIX) => UsageKind::Reexport,
            Ecosystem::Npm if found.as_str().contains(REQUIRE_CALL) => UsageKind::Require,
            Ecosystem::Npm
            | Ecosystem::NuGet
            | Ecosystem::PyPi
            | Ecosystem::Go
            | Ecosystem::Maven
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => UsageKind::Import,
        };
        Some((column, kind, bounded_text(line_text)))
    }
}

fn bounded_text(text: &str) -> String {
    let trimmed = text.trim();
    let mut end = trimmed.len().min(MAX_USAGE_TEXT_BYTES);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_owned()
}
