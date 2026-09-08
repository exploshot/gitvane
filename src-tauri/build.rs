const MCP_FEATURE_ENV: &str = "CARGO_FEATURE_MCP_BRIDGE";
const CONFIG_ENV: &str = "TAURI_CONFIG";
const PROFILE_ENV: &str = "PROFILE";
const DEBUG_PROFILE: &str = "debug";
const BRIDGE_PERMISSION_PREFIX: &str = "mcp-bridge:";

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
    validate_overlay()?;
    tauri_build::build();
    Ok(())
}
