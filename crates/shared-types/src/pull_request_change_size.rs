use shared_errors::{Error, Result};
use text_sources::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeSizeStatus {
    Counted,
    TooLarge,
}

impl ChangeSizeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Counted => "counted",
            Self::TooLarge => "too_large",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "counted" => Ok(Self::Counted),
            "too_large" => Ok(Self::TooLarge),
            _ => Err(Error::Validation { reason: copy::INVALID_CHANGE_SIZE_STATUS.to_owned() }),
        }
    }
}
