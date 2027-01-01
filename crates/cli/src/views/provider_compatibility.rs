use crate::copy;
use shared_types::provider::{ProviderCompatibility, ProviderCompatibilityVerdict};
use texts::errors::shown;

use crate::views::sanitize;

const LIST_SEPARATOR: &str = ", ";

pub fn render(compatibility: &ProviderCompatibility) -> String {
    let verdict = match compatibility.verdict {
        ProviderCompatibilityVerdict::Compatible => copy::COMPATIBILITY_COMPATIBLE,
        ProviderCompatibilityVerdict::BelowMinimum => copy::COMPATIBILITY_BELOW_MINIMUM,
        ProviderCompatibilityVerdict::Unverified => copy::COMPATIBILITY_UNVERIFIED,
    };
    let minimum = sanitize(&compatibility.minimum_version);
    let versions = match &compatibility.server_version {
        Some(release) => copy::compatibility_server(sanitize(release), minimum),
        None => copy::compatibility_minimum(minimum),
    };
    let unavailable = if compatibility.unavailable_capabilities.is_empty() {
        copy::COMPATIBILITY_NONE.to_owned()
    } else {
        compatibility
            .unavailable_capabilities
            .iter()
            .map(|capability| shown(capability.label()))
            .collect::<Vec<_>>()
            .join(LIST_SEPARATOR)
    };
    format!("{}\n", copy::compatibility_line(verdict, versions, unavailable))
}
