const MCP_FEATURE_ENV: &str = "CARGO_FEATURE_MCP_BRIDGE";
const CONFIG_ENV: &str = "TAURI_CONFIG";
const PROFILE_ENV: &str = "PROFILE";
const DEBUG_PROFILE: &str = "debug";
const BRIDGE_PERMISSION_PREFIX: &str = "mcp-bridge:";
const MCP_OVERLAY_PATH: &str = "tauri.mcp.conf.json";
const OUT_DIR_ENV: &str = "OUT_DIR";
const CAPABILITIES_FILE_NAME: &str = "capabilities.json";
const EMBEDDED_CAPABILITIES_ENV: &str = "NGG_EMBEDDED_CAPABILITIES_JSON";
const TARGET_ENV: &str = "TARGET";
const SIDECAR_NAME: &str = "gitvane-structural-helper";
const SIDECAR_WRAPPER: &str = "#!/bin/sh\nexec \"${0%/*}/ngg\" --gitvane-structural-helper\n";
const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const MACH_O_MAGIC: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];
const INVALID_RELEASE_SIDECAR: &str =
    "release structural helper must be a native macOS or Linux binary";
#[cfg(unix)]
const SIDECAR_EXECUTABLE_MODE: u32 = 0o755;

fn ensure_sidecar() -> shared_errors::Result<()> {
    use std::io::Read;

    let profile = std::env::var(PROFILE_ENV).map_err(|_| shared_errors::Error::Validation {
        reason: "Cargo must provide the build profile".into(),
    })?;
    let target = std::env::var(TARGET_ENV).map_err(|_| shared_errors::Error::Validation {
        reason: "Cargo must provide the target triple".into(),
    })?;
    let path = std::path::Path::new("binaries").join(format!("{SIDECAR_NAME}-{target}"));
    if profile != DEBUG_PROFILE {
        let mut magic = [0; 4];
        let mut file = std::fs::File::open(&path).map_err(|_| {
            shared_errors::Error::Validation { reason: INVALID_RELEASE_SIDECAR.into() }
        })?;
        file.read_exact(&mut magic).map_err(|_| shared_errors::Error::Validation {
            reason: INVALID_RELEASE_SIDECAR.into(),
        })?;
        if (target.ends_with("unknown-linux-gnu") && magic == ELF_MAGIC)
            || (target.ends_with("apple-darwin") && magic == MACH_O_MAGIC)
        {
            return Ok(());
        }
        return Err(shared_errors::Error::Validation { reason: INVALID_RELEASE_SIDECAR.into() });
    }
    if path.exists() {
        return Ok(());
    }
    std::fs::create_dir_all("binaries").map_err(|error| shared_errors::Error::Repo {
        operation: "stage_structural_helper",
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    std::fs::write(&path, SIDECAR_WRAPPER).map_err(|error| shared_errors::Error::Repo {
        operation: "stage_structural_helper",
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(SIDECAR_EXECUTABLE_MODE))
            .map_err(|error| shared_errors::Error::Repo {
            operation: "stage_structural_helper",
            path: Some(path.clone()),
            detail: error.to_string(),
        })?;
    }
    Ok(())
}

fn contains_bridge_permission(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(value) => value.starts_with(BRIDGE_PERMISSION_PREFIX),
        serde_json::Value::Array(values) => values.iter().any(contains_bridge_permission),
        serde_json::Value::Object(values) => values.values().any(contains_bridge_permission),
        _ => false,
    }
}

fn validate_overlay() -> shared_errors::Result<()> {
    let raw = match std::env::var(CONFIG_ENV) {
        Ok(raw) => raw,
        Err(std::env::VarError::NotPresent) => return Ok(()),
        Err(_) => {
            return Err(shared_errors::Error::Validation {
                reason: "TAURI_CONFIG must be valid Unicode JSON".into(),
            });
        }
    };
    let config: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
        shared_errors::Error::Validation { reason: "TAURI_CONFIG must be valid JSON".into() }
    })?;
    let global_tauri =
        config.pointer("/app/withGlobalTauri") == Some(&serde_json::Value::Bool(true));
    if !global_tauri && !contains_bridge_permission(&config) {
        return Ok(());
    }
    let profile = std::env::var(PROFILE_ENV).map_err(|_| shared_errors::Error::Validation {
        reason: "Cargo must provide the build profile".into(),
    })?;
    if std::env::var_os(MCP_FEATURE_ENV).is_none() || profile != DEBUG_PROFILE {
        return Err(shared_errors::Error::Validation {
            reason:
                "The MCP configuration overlay requires the mcp-bridge feature and debug profile"
                    .into(),
        });
    }
    Ok(())
}

fn main() -> shared_errors::Result<()> {
    println!("cargo:rerun-if-env-changed={CONFIG_ENV}");
    println!("cargo:rerun-if-env-changed={MCP_FEATURE_ENV}");
    println!("cargo:rerun-if-env-changed={PROFILE_ENV}");
    // TAURI_CONFIG carries the overlay inline (see NGG-270); this path watch
    // is a fresh-invocation safety net, not the delivery mechanism itself.
    if std::path::Path::new(MCP_OVERLAY_PATH).exists() {
        println!("cargo:rerun-if-changed={MCP_OVERLAY_PATH}");
    }
    validate_overlay()?;
    ensure_sidecar()?;
    tauri_build::build();
    let out_dir = std::env::var(OUT_DIR_ENV).map_err(|_| shared_errors::Error::Validation {
        reason: "Cargo must provide OUT_DIR".into(),
    })?;
    println!("cargo:rustc-env={EMBEDDED_CAPABILITIES_ENV}={out_dir}/{CAPABILITIES_FILE_NAME}");
    Ok(())
}
