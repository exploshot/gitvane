use diesel::deserialize::FromSqlRow;
use diesel::expression::AsExpression;
use shared_errors::{Error, Result};

use crate::sql::error::{bounded_value, sql_err};
use crate::sql::tables::SQL_RECORD_SUBJECT;
use crate::sql::types::text_column;

pub const RECORD_ID_BYTES: usize = 16;
pub const RECORD_ID_LENGTH: usize = RECORD_ID_BYTES * 2;

const HEX_DIGITS: [u8; 16] = *b"0123456789abcdef";
const HEX_HIGH_SHIFT: u32 = 4;
const HEX_LOW_MASK: u8 = 0x0f;
const HEX_DIGITS_PER_BYTE: usize = 2;
const ENTROPY_OPERATION: &str = "record_id_entropy";
const INVALID_RECORD_ID: &str = "record id must be 32 lowercase hexadecimal characters";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub struct RecordId(String);

impl RecordId {
    pub(crate) fn render_hex_digest(prefix: &str, bytes: &[u8]) -> String {
        let mut rendered = String::with_capacity(prefix.len() + bytes.len() * HEX_DIGITS_PER_BYTE);
        rendered.push_str(prefix);
        for byte in bytes {
            rendered.push(char::from(HEX_DIGITS[usize::from(*byte >> HEX_HIGH_SHIFT)]));
            rendered.push(char::from(HEX_DIGITS[usize::from(*byte & HEX_LOW_MASK)]));
        }
        rendered
    }

    pub fn generate() -> Result<Self> {
        let mut raw = [0u8; RECORD_ID_BYTES];
        getrandom::fill(&mut raw).map_err(sql_err(ENTROPY_OPERATION, SQL_RECORD_SUBJECT))?;
        Ok(Self(Self::render_hex_digest("", &raw)))
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let acceptable = raw.len() == RECORD_ID_LENGTH
            && raw.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
        if !acceptable {
            return Err(Error::Validation {
                reason: format!("{INVALID_RECORD_ID}: {}", bounded_value(raw)),
            });
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

text_column!(RecordId);
