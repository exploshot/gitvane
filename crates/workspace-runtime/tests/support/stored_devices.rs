use sha2::{Digest, Sha256};
use std::os::unix::fs::FileExt;

pub const LOCK_SLOT_SIZE: usize = 2048;
pub const CONTROL_HEADER_SIZE: usize = 512;
const LENGTH_SIZE: usize = size_of::<u32>();
const DIGEST_SIZE: usize = 32;

pub type StoredDeviceResult<T> = Result<T, Box<dyn std::error::Error>>;

pub fn change_stored_devices(value: &mut serde_json::Value) -> StoredDeviceResult<usize> {
    match value {
        serde_json::Value::Object(fields)
            if fields.contains_key("dev") && fields.contains_key("ino") =>
        {
            let device = fields
                .get_mut("dev")
                .ok_or_else(|| std::io::Error::other("lease device missing"))?;
            let previous = device
                .as_u64()
                .ok_or_else(|| std::io::Error::other("lease device is not an integer"))?;
            *device = serde_json::Value::from(previous.wrapping_add(1));
            Ok(1)
        }
        serde_json::Value::Object(fields) => {
            let mut changed = 0;
            for child in fields.values_mut() {
                changed += change_stored_devices(child)?;
            }
            Ok(changed)
        }
        _ => Ok(0),
    }
}

pub fn rewrite_stored_devices(
    file: &std::fs::File,
    offset: usize,
    size: usize,
    expected_identities: usize,
) -> StoredDeviceResult<()> {
    let mut bytes = vec![0; size];
    file.read_exact_at(&mut bytes, u64::try_from(offset)?)?;
    let length = usize::try_from(u32::from_be_bytes(bytes[..LENGTH_SIZE].try_into()?))?;
    assert!(length <= size - LENGTH_SIZE - DIGEST_SIZE);
    let end = LENGTH_SIZE + length;
    let payload = &bytes[LENGTH_SIZE..end];
    assert_eq!(&bytes[end..end + DIGEST_SIZE], Sha256::digest(payload).as_slice());
    let mut value: serde_json::Value = serde_json::from_slice(payload)?;
    assert_eq!(change_stored_devices(&mut value)?, expected_identities);
    let payload = serde_json::to_vec(&value)?;
    assert!(payload.len() <= size - LENGTH_SIZE - DIGEST_SIZE);
    let mut rewritten = vec![0; size];
    rewritten[..LENGTH_SIZE].copy_from_slice(&u32::try_from(payload.len())?.to_be_bytes());
    rewritten[LENGTH_SIZE..LENGTH_SIZE + payload.len()].copy_from_slice(&payload);
    rewritten[LENGTH_SIZE + payload.len()..LENGTH_SIZE + payload.len() + DIGEST_SIZE]
        .copy_from_slice(&Sha256::digest(&payload));
    file.write_all_at(&rewritten, u64::try_from(offset)?)?;
    Ok(())
}
