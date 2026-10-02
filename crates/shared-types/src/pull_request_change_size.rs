use shared_errors::{Error, Result};

const INVALID_CHANGE_SIZE_STATUS: &str = "stored pull request change size status is invalid";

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
            _ => Err(Error::Validation { reason: INVALID_CHANGE_SIZE_STATUS.to_owned() }),
        }
    }
}
