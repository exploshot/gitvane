use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;
use shared_types::license_within_cap;

use crate::config_export::DENY_CONFIG_PATH;
use crate::locate::parse_failed;

const CARGO_MANIFEST: &str = "Cargo.toml";
const NPM_MANIFEST: &str = "package.json";
const LICENSE_FILES: [&str; 7] =
    ["LICENSE", "LICENSE.md", "LICENSE.txt", "LICENCE", "LICENCE.md", "COPYING", "COPYING.md"];
const DUAL_LICENSE_FILES: [&str; 2] = ["LICENSE-APACHE", "LICENSE-MIT"];
const LICENSE_HEAD_CHARS: usize = 1_000;
const ANY_SEPARATOR: &str = " OR ";

const LICENSE_TITLES: [(&[&str], &str); 17] = [
    (&["AFFERO GENERAL PUBLIC LICENSE", "VERSION 3"], "AGPL-3.0"),
    (&["LESSER GENERAL PUBLIC LICENSE", "VERSION 2.1"], "LGPL-2.1"),
    (&["LESSER GENERAL PUBLIC LICENSE", "VERSION 3"], "LGPL-3.0"),
    (&["LIBRARY GENERAL PUBLIC LICENSE VERSION 2"], "LGPL-2.0"),
    (&["GNU GENERAL PUBLIC LICENSE", "VERSION 3"], "GPL-3.0"),
    (&["GNU GENERAL PUBLIC LICENSE", "VERSION 2"], "GPL-2.0"),
    (&["MOZILLA PUBLIC LICENSE", "2.0"], "MPL-2.0"),
    (&["APACHE LICENSE", "VERSION 2.0"], "Apache-2.0"),
    (&["BUSINESS SOURCE LICENSE"], "BUSL-1.1"),
    (&["SERVER SIDE PUBLIC LICENSE"], "SSPL-1.0"),
    (&["ELASTIC LICENSE 2.0"], "Elastic-2.0"),
    (&["BOOST SOFTWARE LICENSE"], "BSL-1.0"),
    (&["CC0 1.0 UNIVERSAL"], "CC0-1.0"),
    (&["PERMISSION IS HEREBY GRANTED, FREE OF CHARGE"], "MIT"),
    (&["REDISTRIBUTION AND USE IN SOURCE AND BINARY FORMS"], "BSD-3-Clause"),
    (&["PERMISSION TO USE, COPY, MODIFY, AND/OR DISTRIBUTE"], "ISC"),
    (&["FREE AND UNENCUMBERED SOFTWARE"], "Unlicense"),
];

pub fn is_license_rule(name: &str) -> bool {
    name == DENY_CONFIG_PATH
}

pub fn license_sources() -> impl Iterator<Item = &'static str> {
    [CARGO_MANIFEST, NPM_MANIFEST, DENY_CONFIG_PATH]
        .into_iter()
        .chain(LICENSE_FILES)
        .chain(DUAL_LICENSE_FILES)
}

pub fn is_license_source(name: &str) -> bool {
    license_sources().any(|known| known == name)
}

pub fn repository_license(documents: &BTreeMap<String, Vec<u8>>) -> Result<Option<String>> {
    if let Some(bytes) = documents.get(CARGO_MANIFEST) {
        let failed = |detail: String| parse_failed(CARGO_MANIFEST, detail);
        let text = std::str::from_utf8(bytes).map_err(|error| failed(error.to_string()))?;
        let document: toml::Value =
            toml::from_str(text).map_err(|error| failed(error.to_string()))?;
        let declared = [
            document.get("package"),
            document.get("workspace").and_then(|workspace| workspace.get("package")),
        ]
        .into_iter()
        .flatten()
        .find_map(|package| package.get("license").and_then(toml::Value::as_str));
        if let Some(license) = declared.filter(|license| license_within_cap(license)) {
            return Ok(Some(license.to_owned()));
        }
    }
    if let Some(bytes) = documents.get(NPM_MANIFEST) {
        let document: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| parse_failed(NPM_MANIFEST, error.to_string()))?;
        let declared = document.get("license").and_then(serde_json::Value::as_str);
        if let Some(license) = declared.filter(|license| license_within_cap(license)) {
            return Ok(Some(license.to_owned()));
        }
    }
    if let Some(bytes) = LICENSE_FILES.iter().find_map(|name| documents.get(*name)) {
        return Ok(license_of_text(bytes).map(str::to_owned));
    }
    let dual: Option<BTreeSet<&str>> = DUAL_LICENSE_FILES
        .iter()
        .filter_map(|name| documents.get(*name))
        .map(|bytes| license_of_text(bytes))
        .collect();
    Ok(dual
        .filter(|found| !found.is_empty())
        .map(|found| found.into_iter().collect::<Vec<_>>().join(ANY_SEPARATOR)))
}

fn license_of_text(bytes: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(bytes);
    let mut head = String::new();
    for word in text.split_whitespace() {
        if head.len() >= LICENSE_HEAD_CHARS {
            break;
        }
        head.push_str(&word.to_uppercase());
        head.push(' ');
    }
    LICENSE_TITLES
        .iter()
        .find(|(needles, _)| needles.iter().all(|needle| head.contains(needle)))
        .map(|(_, license)| *license)
}
