#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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

    let specta_builder = ngg::specta_builder();

    let result = tauri::Builder::default()
        .invoke_handler(specta_builder.invoke_handler())
        .manage(AppState { runtime })
        .run(tauri::generate_context!());

    if let Err(err) = result {
        eprintln!("fatal: tauri application exited with an error: {err}");
        std::process::exit(1);
    }
}
