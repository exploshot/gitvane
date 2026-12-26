use shared_errors::Error;
use shared_types::text_safety::escape_control;

const RAW_PATH_PREFIX: &str = "git-raw-path:";
const NAME_NOT_UTF8: &str = "(name not UTF-8)";
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const LOW_NIBBLE_MASK: u8 = 0x0f;
const HEX_ALPHA_OFFSET: u8 = 10;

pub fn is_raw_path_identity(path: &str) -> Result<bool, Error> {
    if !path.starts_with(RAW_PATH_PREFIX) {
        return Ok(false);
    }
    crate::validation::validated_diff_path(path)?;
    Ok(true)
}

pub(crate) fn encode(bytes: &[u8]) -> String {
    if let Ok(path) = std::str::from_utf8(bytes)
        && !path.starts_with(RAW_PATH_PREFIX)
    {
        return path.to_owned();
    }
    let mut encoded = String::with_capacity(RAW_PATH_PREFIX.len() + bytes.len() * 2);
    encoded.push_str(RAW_PATH_PREFIX);
    for byte in bytes {
        encoded.push(char::from(HEX_DIGITS[usize::from(*byte >> 4)]));
        encoded.push(char::from(HEX_DIGITS[usize::from(*byte & LOW_NIBBLE_MASK)]));
    }
    encoded
}

pub fn readable_path(identity: &str) -> Option<String> {
    identity
        .starts_with(RAW_PATH_PREFIX)
        .then(|| decode(identity).ok())
        .flatten()
        .map(|bytes| visible(&bytes))
}

fn visible(bytes: &[u8]) -> String {
    bytes
        .utf8_chunks()
        .map(|chunk| {
            let shown: String =
                chunk.invalid().iter().map(|byte| format!("\\x{byte:02x}")).collect();
            format!("{}{shown}", chunk.valid())
        })
        .collect()
}

pub fn marked_name(identity: &str, name: &str) -> String {
    match decode(identity) {
        Ok(bytes) if std::str::from_utf8(&bytes).is_ok() => escape_control(name),
        Ok(_) | Err(_) => format!("{} {NAME_NOT_UTF8}", escape_control(name)),
    }
}

pub fn shown_path(identity: &str) -> String {
    match readable_path(identity) {
        Some(name) => marked_name(identity, &name),
        None => escape_control(identity),
    }
}

pub fn literal_path_identity(path: &str) -> String {
    encode(path.as_bytes())
}

pub(crate) fn decode(path: &str) -> Result<Vec<u8>, Error> {
    let Some(hex) = path.strip_prefix(RAW_PATH_PREFIX) else {
        return Ok(path.as_bytes().to_vec());
    };
    if hex.is_empty() || hex.len() % 2 != 0 {
        return Err(invalid_path_identity());
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let high = hex_digit(pair[0]).ok_or_else(invalid_path_identity)?;
        let low = hex_digit(pair[1]).ok_or_else(invalid_path_identity)?;
        bytes.push((high << 4) | low);
    }
    if encode(&bytes) != path {
        return Err(invalid_path_identity());
    }
    Ok(bytes)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + HEX_ALPHA_OFFSET),
        _ => None,
    }
}

fn invalid_path_identity() -> Error {
    Error::Validation { reason: "invalid Git path identity".to_string() }
}
