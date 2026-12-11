use shared_types::provider::{ProviderCompatibility, ProviderCompatibilityVerdict};

use crate::views::sanitize;

const COMPATIBLE: &str = "compatible";
const BELOW_MINIMUM: &str = "below minimum";
const UNVERIFIED: &str = "unverified";
const NONE_UNAVAILABLE: &str = "none";
const LIST_SEPARATOR: &str = ", ";

pub fn render(compatibility: &ProviderCompatibility) -> String {
    let verdict = match compatibility.verdict {
        ProviderCompatibilityVerdict::Compatible => COMPATIBLE,
        ProviderCompatibilityVerdict::BelowMinimum => BELOW_MINIMUM,
        ProviderCompatibilityVerdict::Unverified => UNVERIFIED,
    };
    let server = match &compatibility.server_version {
        Some(release) => format!("server {}, ", sanitize(release)),
        None => String::new(),
    };
    let unavailable = if compatibility.unavailable_capabilities.is_empty() {
        NONE_UNAVAILABLE.to_owned()
    } else {
        compatibility
            .unavailable_capabilities
            .iter()
            .map(|capability| capability.label())
            .collect::<Vec<_>>()
            .join(LIST_SEPARATOR)
    };
    format!(
        "{verdict} ({server}minimum {}); unavailable: {unavailable}\n",
        sanitize(&compatibility.minimum_version)
    )
}
