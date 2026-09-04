#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::Manager;

fn main() {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("fatal: failed to start tokio runtime: {err}");
            std::process::exit(1);
        }
    };

    let specta_builder = ngg::specta_builder();

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(specta_builder.invoke_handler())
        .manage(runtime)
        .setup(|app| -> Result<(), Box<dyn std::error::Error>> {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .map_err(|err| shared_errors::Error::Ipc { detail: err.to_string() })?;
            let store_handle = store::open_app_store(&app_data_dir)?;
            let store_managed = app.manage(store_handle);
            if !store_managed {
                return Err(Box::new(shared_errors::Error::Ipc {
                    detail: "commit graph store state is already managed".to_string(),
                }));
            }
            Ok(())
        })
        .run(tauri::generate_context!());

    if let Err(err) = result {
        eprintln!("fatal: tauri application exited with an error: {err}");
        std::process::exit(1);
    }
}
