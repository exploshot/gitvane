use semver::{Version, VersionReq};
use serde::Deserialize;
use shared_errors::Result;
use spdx::{Expression, LicenseReq, Licensee};

use crate::config_export::DENY_CONFIG_PATH;
use crate::locate::parse_failed;

#[derive(Default, Deserialize)]
struct DenyDocument {
    #[serde(default)]
    licenses: LicensesTable,
}

#[derive(Default, Deserialize)]
struct LicensesTable {
    allow: Option<Vec<String>>,
    #[serde(default)]
    deny: Vec<String>,
    #[serde(default)]
    exceptions: Vec<ExceptionTable>,
}

#[derive(Deserialize)]
struct ExceptionTable {
    #[serde(rename = "crate", alias = "name")]
    package: String,
    version: Option<String>,
    allow: Vec<String>,
}

#[derive(Debug)]
pub struct DenyLicenses {
    allow: Option<Vec<Licensee>>,
    deny: Vec<Licensee>,
    exceptions: Vec<Exception>,
}

#[derive(Debug)]
struct Exception {
    package: String,
    versions: Option<VersionReq>,
    allow: Vec<Licensee>,
}

impl Exception {
    fn parse(table: ExceptionTable) -> Result<Self> {
        let versions = table
            .version
            .map(|wanted| {
                VersionReq::parse(&wanted)
                    .map_err(|error| parse_failed(DENY_CONFIG_PATH, error.to_string()))
            })
            .transpose()?;
        Ok(Self { package: table.package, versions, allow: licensees(&table.allow)? })
    }

    fn covers(&self, package: &str, version: &str) -> bool {
        let named = match self.package.split_once('@') {
            Some((name, wanted)) => name == package && wanted == version,
            None => self.package == package,
        };
        named
            && self.versions.as_ref().is_none_or(|wanted| {
                Version::parse(version).is_ok_and(|held| wanted.matches(&held))
            })
    }
}

fn licensees(entries: &[String]) -> Result<Vec<Licensee>> {
    entries
        .iter()
        .map(|entry| {
            Licensee::parse(entry)
                .map_err(|error| parse_failed(DENY_CONFIG_PATH, error.to_string()))
        })
        .collect()
}

impl DenyLicenses {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let failed = |detail: String| parse_failed(DENY_CONFIG_PATH, detail);
        let text = std::str::from_utf8(bytes).map_err(|error| failed(error.to_string()))?;
        let document: DenyDocument =
            toml::from_str(text).map_err(|error| failed(error.to_string()))?;
        let table = document.licenses;
        Ok(Self {
            allow: table.allow.as_deref().map(licensees).transpose()?,
            deny: licensees(&table.deny)?,
            exceptions: table
                .exceptions
                .into_iter()
                .map(Exception::parse)
                .collect::<Result<_>>()?,
        })
    }

    pub(crate) fn refuses(
        &self,
        expression: &Expression,
        package: &str,
        version: &str,
    ) -> Option<bool> {
        let kept = |requirement: &LicenseReq| {
            !self.deny.iter().any(|denied| denied.satisfies(requirement))
        };
        if !expression.evaluate(kept) {
            return Some(true);
        }
        let allow = self.allow.as_ref()?;
        let excepted: Vec<&Licensee> = self
            .exceptions
            .iter()
            .filter(|exception| exception.covers(package, version))
            .flat_map(|exception| &exception.allow)
            .collect();
        Some(!expression.evaluate(|requirement| {
            kept(requirement)
                && allow
                    .iter()
                    .chain(excepted.iter().copied())
                    .any(|licensee| licensee.satisfies(requirement))
        }))
    }
}
