use std::net::Ipv6Addr;

use diesel::deserialize::FromSqlRow;
use diesel::expression::AsExpression;
use shared_errors::{Error, Result};

use crate::sql::types::text_column;

pub const MAX_PROVIDER_HOST_BYTES: usize = 253;

const MAX_HOST_LABEL_BYTES: usize = 63;
const LABEL_SEPARATOR: char = '.';
const LABEL_HYPHEN: char = '-';
const LABEL_UNDERSCORE: char = '_';
const IPV6_LITERAL_OPEN: char = '[';
const IPV6_LITERAL_CLOSE: char = ']';
const MALFORMED_PROVIDER_HOST: &str =
    "provider host must be a dns name or ipv6 literal with no scheme, port or path";

// see NGG-344: one normalization shared by the write and the lookup side, so a
// stored host never drifts out of SQLite BINARY equality with a remote host.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub struct ProviderHost(String);

impl ProviderHost {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.is_empty()
            || raw.len() > MAX_PROVIDER_HOST_BYTES
            || raw.chars().any(|value| value.is_control() || value.is_whitespace())
        {
            return Err(refused());
        }
        let mut normalized = raw.to_ascii_lowercase();
        if normalized.ends_with(LABEL_SEPARATOR) {
            normalized.truncate(normalized.len() - LABEL_SEPARATOR.len_utf8());
        }
        if normalized.is_empty() {
            return Err(refused());
        }
        if !is_ipv6_literal(&normalized) && !is_dns_name(&normalized) {
            return Err(refused());
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// see NGG-344: url::Url::host_str yields the bracketed form for an address
// literal, so the bracketed form is what both sides of the equality hold.
fn is_ipv6_literal(value: &str) -> bool {
    value
        .strip_prefix(IPV6_LITERAL_OPEN)
        .and_then(|inner| inner.strip_suffix(IPV6_LITERAL_CLOSE))
        .is_some_and(|address| address.parse::<Ipv6Addr>().is_ok())
}

fn is_dns_name(value: &str) -> bool {
    value.split(LABEL_SEPARATOR).all(|label| {
        !label.is_empty()
            && label.len() <= MAX_HOST_LABEL_BYTES
            && !label.starts_with(LABEL_HYPHEN)
            && !label.ends_with(LABEL_HYPHEN)
            && label.chars().all(is_label_character)
    })
}

fn is_label_character(value: char) -> bool {
    value.is_ascii_alphanumeric() || value == LABEL_HYPHEN || value == LABEL_UNDERSCORE
}

fn refused() -> Error {
    Error::Validation { reason: MALFORMED_PROVIDER_HOST.to_string() }
}

text_column!(ProviderHost);
