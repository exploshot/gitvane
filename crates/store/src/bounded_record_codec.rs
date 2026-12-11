use bincode::Options;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;

pub(crate) fn encode<T: Serialize>(
    value: &T,
    limit: u64,
    operation: &'static str,
    context: &str,
) -> Result<Vec<u8>, Error> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .serialize(value)
        .map_err(crate::error::store_err(operation, context))
}

pub(crate) fn decode<T: DeserializeOwned>(
    bytes: &[u8],
    limit: u64,
    operation: &'static str,
    context: &str,
    over_limit: &str,
) -> Result<T, Error> {
    if bytes.len() as u64 > limit {
        return Err(crate::error::store_failure(operation, context, over_limit));
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(crate::error::store_err(operation, context))
}
