#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod error;
mod ipc;

#[allow(dead_code)]
struct AppState {
    runtime: tokio::runtime::Runtime,
}

fn main() {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("fatal: failed to start tokio runtime: {err}");
            std::process::exit(1);
        }
    };

    let specta_builder =
        tauri_specta::Builder::<tauri::Wry>::new().commands(tauri_specta::collect_commands![]);

    let result = tauri::Builder::default()
        .invoke_handler(specta_builder.invoke_handler())
        .manage(AppState { runtime })
        .run(tauri::generate_context!());

    if let Err(err) = result {
        eprintln!("fatal: tauri application exited with an error: {err}");
        std::process::exit(1);
    }
}
