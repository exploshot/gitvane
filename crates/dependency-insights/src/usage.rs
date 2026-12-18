use regex::Regex;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::{MAX_USAGE_TEXT_BYTES, UsageKind};
use shared_types::dependency_insights::{DependencyIdentity, Ecosystem};

const RUST_EXTENSIONS: [&str; 1] = ["rs"];
const SCRIPT_EXTENSIONS: [&str; 10] =
    ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte"];
const EXCLUDED_DIRECTORIES: [&str; 2] = ["target", "node_modules"];
const RUST_IMPORT_PREFIXES: [&str; 2] = ["use ", "extern crate"];
const REEXPORT_PREFIX: &str = "pub use";
const EXPORT_PREFIX: &str = "export";
const REQUIRE_CALL: &str = "require(";
const PATTERN_INVALID: &str = "usage pattern does not compile";

pub struct UsageMatcher {
    pattern: String,
    ecosystem: Ecosystem,
    compiled: Regex,
}

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::UsageQueryInvalid { detail: detail.to_owned() },
    }
}

impl UsageMatcher {
    pub fn new(identity: &DependencyIdentity) -> Result<Self> {
        let pattern = match identity.ecosystem {
            Ecosystem::CratesIo => {
                let library = regex::escape(&identity.name.replace('-', "_"));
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
        };
        let compiled = Regex::new(&pattern).map_err(|_| invalid(PATTERN_INVALID))?;
        Ok(Self { pattern, ecosystem: identity.ecosystem, compiled })
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn pathspecs(roots: &[String], identity: &DependencyIdentity) -> Vec<String> {
        if !roots.is_empty() {
            return roots.to_vec();
        }
        match identity.manifest_path.rsplit_once('/') {
            Some((directory, _)) => vec![directory.to_owned()],
            None => Vec::new(),
        }
    }

    fn extensions(&self) -> &'static [&'static str] {
        match self.ecosystem {
            Ecosystem::CratesIo => &RUST_EXTENSIONS,
            Ecosystem::Npm => &SCRIPT_EXTENSIONS,
        }
    }

    fn wanted_path(&self, path: &str) -> bool {
        let extension = path.rsplit_once('.').map(|(_, extension)| extension);
        extension.is_some_and(|extension| self.extensions().contains(&extension))
            && !path.split('/').any(|part| EXCLUDED_DIRECTORIES.contains(&part))
    }

    pub fn classify(&self, path: &str, line_text: &str) -> Option<(u32, UsageKind, String)> {
        if !self.wanted_path(path) {
            return None;
        }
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
            Ecosystem::Npm => UsageKind::Import,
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
