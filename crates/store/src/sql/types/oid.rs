use diesel::deserialize::FromSqlRow;
use diesel::expression::AsExpression;
use shared_errors::{Error, Result};

use crate::sql::error::bounded_value;
use crate::sql::types::text_column;

pub const SHORT_OID_LENGTH: usize = 40;
pub const LONG_OID_LENGTH: usize = 64;

const INVALID_OID: &str = "commit oid must be 40 or 64 lowercase hexadecimal characters";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub struct CommitOid(String);

impl CommitOid {
    pub fn parse(raw: &str) -> Result<Self> {
        let acceptable = (raw.len() == SHORT_OID_LENGTH || raw.len() == LONG_OID_LENGTH)
            && raw.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
        if !acceptable {
            return Err(Error::Validation {
                reason: format!("{INVALID_OID}: {}", bounded_value(raw)),
            });
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

text_column!(CommitOid);
