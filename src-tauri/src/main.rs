#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(feature = "mcp-bridge", not(debug_assertions)))]
compile_error!("The mcp-bridge feature is restricted to debug builds.");

use tauri::Manager;

#[cfg(all(feature = "mcp-bridge", debug_assertions))]
mod mcp {
    const ENABLED_ENV: &str = "GITVANE_MCP_ENABLED";
    const TOKEN_ENV: &str = "GITVANE_MCP_TOKEN";
    const TOKEN_HEX_LENGTH: usize = 64;
    const BIND_ADDRESS: &str = "127.0.0.1";
    const BASE_PORT: u16 = 19323;

    pub(super) fn configure(
        builder: tauri::Builder<tauri::Wry>,
        global_tauri: bool,
    ) -> shared_errors::Result<tauri::Builder<tauri::Wry>> {
        match std::env::var(ENABLED_ENV) {
            Err(std::env::VarError::NotPresent) => return Ok(builder),
            Ok(value) if value == "1" => {}
            _ => {
                return Err(shared_errors::Error::Validation {
                    reason: format!("{ENABLED_ENV} must be 1 when set"),
                });
            }
        }
        if !global_tauri {
            return Err(shared_errors::Error::Validation {
                reason: "MCP requires the explicit tauri.mcp.conf.json development overlay".into(),
            });
        }
        let token = std::env::var(TOKEN_ENV).map_err(|_| shared_errors::Error::Validation {
            reason: format!("{TOKEN_ENV} must contain a 64-character hexadecimal token"),
        })?;
        if token.len() != TOKEN_HEX_LENGTH || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(shared_errors::Error::Validation {
                reason: format!("{TOKEN_ENV} must contain a 64-character hexadecimal token"),
            });
        }
        Ok(builder.plugin(
            tauri_plugin_mcp_bridge::Builder::new()
                .bind_address(BIND_ADDRESS)
                .base_port(BASE_PORT)
                .build(),
        ))
    }
}

fn main() {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("fatal: failed to start tokio runtime: {err}");
            std::process::exit(1);
        }
    };

    let specta_builder = ngg::specta_builder();

    let context = tauri::generate_context!();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(specta_builder.invoke_handler())
        .manage(runtime)
        .setup(|app| -> Result<(), Box<dyn std::error::Error>> {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .map_err(|err| shared_errors::Error::Ipc { detail: err.to_string() })?;
            let store_handle = store::open_app_store(&app_data_dir)?;
            let store_managed = app.manage(std::sync::Arc::new(store_handle));
            if !store_managed {
                return Err(Box::new(shared_errors::Error::Ipc {
                    detail: "commit graph store state is already managed".to_string(),
                }));
            }
            Ok(())
        });

    #[cfg(all(feature = "mcp-bridge", debug_assertions))]
    let builder = match mcp::configure(builder, context.config().app.with_global_tauri) {
        Ok(builder) => builder,
        Err(err) => {
            eprintln!("fatal: MCP development configuration rejected: {err}");
            std::process::exit(1);
        }
    };

    let result = builder.run(context);

    if let Err(err) = result {
        eprintln!("fatal: tauri application exited with an error: {err}");
        std::process::exit(1);
    }
}
