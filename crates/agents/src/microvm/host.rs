use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};

pub fn validate_entitlement(
    signature: std::result::Result<(), i64>,
    entitlement: std::result::Result<Option<bool>, i64>,
) -> Result<()> {
    let reason = if let Err(code) = signature {
        MicroVmRefusal::InvalidSignature { code }
    } else {
        match entitlement {
            Ok(Some(true)) => return Ok(()),
            Ok(_) => MicroVmRefusal::MissingEntitlement,
            Err(code) => MicroVmRefusal::SecurityQueryFailed { code: Some(code) },
        }
    };
    Err(refusal(reason))
}

pub fn validate_sysctl<T>(value: T, query: std::io::Result<usize>) -> Result<T> {
    let actual = query
        .map_err(|error| refusal(MicroVmRefusal::SysctlFailed { errno: error.raw_os_error() }))?;
    let expected = size_of::<T>();
    if actual != expected {
        return Err(refusal(MicroVmRefusal::InvalidSysctlSize { expected, actual }));
    }
    Ok(value)
}

#[cfg(target_os = "macos")]
fn sysctl_value<const N: usize>(name: &std::ffi::CStr) -> Result<[u8; N]> {
    let mut value = [0; N];
    let mut length = N;
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    validate_sysctl(
        value,
        if status == 0 { Ok(length) } else { Err(std::io::Error::last_os_error()) },
    )
}

fn refusal(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason }
}

#[cfg(target_os = "macos")]
pub fn memory_bytes() -> Result<u64> {
    Ok(u64::from_ne_bytes(sysctl_value(c"hw.memsize")?))
}

#[cfg(target_os = "macos")]
pub(super) fn hypervisor_supported() -> Result<bool> {
    const HYPERVISOR_SUPPORTED: i32 = 1;
    Ok(i32::from_ne_bytes(sysctl_value(c"kern.hv_support")?) == HYPERVISOR_SUPPORTED)
}
