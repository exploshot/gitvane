use shared_errors::Error;
use std::path::PathBuf;

pub const DATA_DIR_ENV_VAR: &str = "GITVANE_DATA_DIR";
pub use store::APP_IDENTIFIER;

const EMPTY_DATA_DIR_ENV_VALUE: &str = "GITVANE_DATA_DIR must not be empty";
const NON_UNICODE_DATA_DIR_ENV_VALUE: &str = "GITVANE_DATA_DIR must be valid UTF-8";

pub fn app_data_dir() -> Result<PathBuf, Error> {
    match std::env::var(DATA_DIR_ENV_VAR) {
        Ok(value) if value.is_empty() => {
            Err(Error::Validation { reason: EMPTY_DATA_DIR_ENV_VALUE.to_owned() })
        }
        Ok(value) => Ok(PathBuf::from(value)),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: NON_UNICODE_DATA_DIR_ENV_VALUE.to_owned() })
        }
        Err(std::env::VarError::NotPresent) => store::user_data_dir(),
    }
}
