use serde::de::DeserializeOwned;
use shared_errors::Error;

pub fn parse<T: DeserializeOwned>(
    payload: &str,
    label: &str,
    byte_budget: Option<(usize, &str)>,
) -> Result<T, Error> {
    if let Some((max_bytes, reason)) = byte_budget {
        if payload.len() > max_bytes {
            return Err(Error::Validation { reason: reason.to_owned() });
        }
    }
    let mut deserializer = serde_json::Deserializer::from_str(payload);
    let value = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| Error::Validation { reason: format!("{label}: {error}") })?;
    deserializer
        .end()
        .map_err(|error| Error::Validation { reason: format!("{label}: {error}") })?;
    Ok(value)
}
