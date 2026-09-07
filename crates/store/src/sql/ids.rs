use shared_errors::{Error, Result};

use crate::sql::error::sql_err;
use crate::sql::schema::SQL_RECORD_SUBJECT;

pub const RECORD_ID_BYTES: usize = 16;
pub const RECORD_ID_LENGTH: usize = RECORD_ID_BYTES * 2;

const HEX_DIGITS: [u8; 16] = *b"0123456789abcdef";
const HEX_HIGH_SHIFT: u32 = 4;
const HEX_LOW_MASK: u8 = 0x0f;
const ENTROPY_OPERATION: &str = "record_id_entropy";
const INVALID_RECORD_ID: &str = "record id must be 32 lowercase hexadecimal characters";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordId(String);

impl RecordId {
    pub fn generate() -> Result<Self> {
        let mut raw = [0u8; RECORD_ID_BYTES];
        getrandom::fill(&mut raw).map_err(sql_err(ENTROPY_OPERATION, SQL_RECORD_SUBJECT))?;
        let mut rendered = String::with_capacity(RECORD_ID_LENGTH);
        for byte in raw {
            rendered.push(char::from(HEX_DIGITS[usize::from(byte >> HEX_HIGH_SHIFT)]));
            rendered.push(char::from(HEX_DIGITS[usize::from(byte & HEX_LOW_MASK)]));
        }
        Ok(Self(rendered))
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let acceptable = raw.len() == RECORD_ID_LENGTH
            && raw.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
        if !acceptable {
            return Err(Error::Validation { reason: INVALID_RECORD_ID.to_string() });
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RecordId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl rusqlite::ToSql for RecordId {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        self.0.to_sql()
    }
}
