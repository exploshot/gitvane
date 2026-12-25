use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;

const OVER_WRITE_LIMIT: &str = "record exceeds its byte limit";
const TRAILING_BYTES: &str = "record has trailing bytes";

pub(crate) fn encode<T: Serialize>(
    value: &T,
    limit: u64,
    operation: &'static str,
    context: &str,
) -> Result<Vec<u8>, Error> {
    let size = postcard::experimental::serialized_size(value)
        .map_err(crate::error::store_err(operation, context))?;
    if size as u64 > limit {
        return Err(crate::error::store_failure(operation, context, OVER_WRITE_LIMIT));
    }
    postcard::to_allocvec(value).map_err(crate::error::store_err(operation, context))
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
    let (value, trailing) =
        postcard::take_from_bytes(bytes).map_err(crate::error::store_err(operation, context))?;
    if !trailing.is_empty() {
        return Err(crate::error::store_failure(operation, context, TRAILING_BYTES));
    }
    Ok(value)
}
