use shared_errors::{Error, Result};

const PATCH_HEADER_PREFIX: &[u8] = b"@@ ";

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn parse_unsigned(value: &[u8], field: &str) -> Result<u32> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Err(invalid(format!("provider patch {field} is invalid")));
    }
    let mut parsed = 0u32;
    for digit in value {
        parsed = parsed
            .checked_mul(10)
            .and_then(|value| value.checked_add(u32::from(*digit - b'0')))
            .ok_or_else(|| invalid(format!("provider patch {field} overflowed")))?;
    }
    Ok(parsed)
}

fn parse_range(value: &[u8], field: &str) -> Result<(u32, u32)> {
    let (start, count) = match value.iter().position(|byte| *byte == b',') {
        Some(index) => (&value[..index], &value[index + 1..]),
        None => (value, &b"1"[..]),
    };
    Ok((parse_unsigned(start, field)?, parse_unsigned(count, field)?))
}

pub(crate) fn parse_hunk_header(line: &[u8]) -> Result<(u32, u32, u32, u32)> {
    if !line.starts_with(PATCH_HEADER_PREFIX) {
        return Err(invalid("provider patch hunk header is invalid"));
    }
    let body = &line[PATCH_HEADER_PREFIX.len()..];
    let end = body
        .windows(3)
        .position(|window| window == b" @@")
        .ok_or_else(|| invalid("provider patch hunk header is unterminated"))?;
    let coordinates = &body[..end];
    let mut fields = coordinates.split(|byte| *byte == b' ');
    let old = fields
        .next()
        .and_then(|value| value.strip_prefix(b"-"))
        .ok_or_else(|| invalid("provider patch old hunk range is invalid"))?;
    let new = fields
        .next()
        .and_then(|value| value.strip_prefix(b"+"))
        .ok_or_else(|| invalid("provider patch new hunk range is invalid"))?;
    if fields.next().is_some() {
        return Err(invalid("provider patch hunk coordinates are invalid"));
    }
    let (old_start, old_lines) = parse_range(old, "old hunk range")?;
    let (new_start, new_lines) = parse_range(new, "new hunk range")?;
    if (old_lines > 0 && old_start == 0) || (new_lines > 0 && new_start == 0) {
        return Err(invalid("provider patch hunk range is invalid"));
    }
    Ok((old_start, old_lines, new_start, new_lines))
}
