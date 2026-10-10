use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};

const PACKAGE_FILE: &str = "package.json";
const ADAPTER_DIRECTORY: &str = "gitvane-preview-adapter";
const ADAPTER_SCRIPT: &str = "svelte-adapter.js";
const PLUGIN_SCRIPT: &str = "svelte-plugin.mjs";
const KIT_TEMPLATE: &str = "src/app.html";
const KIT_ASSET_DIRECTORY: &str = "static";
const KIT_HEAD_END: &str = "</head>";
const KIT_SCRIPT: &str =
    "<script type=\"module\" src=\"/gitvane-preview-adapter/svelte-adapter.js\"></script>";
const MAX_PACKAGE_BYTES: u64 = 64 * 1024;
const MAX_TEMPLATE_BYTES: u64 = 256 * 1024;
const CONFIG_NAMES: [&str; 4] =
    ["vite.config.js", "vite.config.mjs", "vite.config.ts", "vite.config.mts"];
const UNAVAILABLE: &str = "Svelte preview setup is unavailable";

fn unavailable() -> Error {
    Error::Validation { reason: UNAVAILABLE.to_owned() }
}

fn package_has_dependency(package: &serde_json::Value, name: &str) -> bool {
    ["dependencies", "devDependencies"].iter().any(|key| {
        package
            .get(key)
            .and_then(|value| value.get(name))
            .and_then(|value| value.as_str())
            .is_some()
    })
}

fn supported_svelte_version(package: &serde_json::Value) -> bool {
    ["dependencies", "devDependencies"]
        .iter()
        .filter_map(|key| package.get(key).and_then(|value| value.get("svelte")))
        .filter_map(serde_json::Value::as_str)
        .map(|version| {
            version.trim_start_matches(|character: char| {
                character == '^'
                    || character == '~'
                    || character == '>'
                    || character == '='
                    || character == ' '
            })
        })
        .any(|version| version.starts_with("4.") || version.starts_with("5."))
}

fn config_path(root: &Path) -> Result<Option<PathBuf>> {
    let mut found = Vec::new();
    for name in CONFIG_NAMES {
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => found.push(path),
            Ok(_) => return Err(unavailable()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(unavailable()),
        }
    }
    if found.len() != 1 {
        return Ok(None);
    }
    Ok(found.pop())
}

pub fn prepare_svelte_preview(root: &Path) -> Result<bool> {
    let package_path = root.join(PACKAGE_FILE);
    let metadata = match fs::metadata(&package_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(unavailable()),
    };
    if !metadata.is_file() || metadata.len() > MAX_PACKAGE_BYTES {
        return Ok(false);
    }
    let bytes = fs::read(&package_path).map_err(|_| unavailable())?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Ok(false);
    }
    let package: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    if !supported_svelte_version(&package)
        || !package_has_dependency(&package, "@sveltejs/vite-plugin-svelte")
    {
        return Ok(false);
    }
    let kit = package_has_dependency(&package, "@sveltejs/kit");
    let adapter = if kit {
        root.join(KIT_ASSET_DIRECTORY).join(ADAPTER_DIRECTORY)
    } else {
        root.join(ADAPTER_DIRECTORY)
    };
    if adapter.exists() {
        return Ok(false);
    }
    if kit {
        let template = root.join(KIT_TEMPLATE);
        let metadata = match fs::metadata(&template) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(unavailable()),
        };
        if !metadata.is_file() || metadata.len() > MAX_TEMPLATE_BYTES {
            return Ok(false);
        }
        let html = fs::read_to_string(&template).map_err(|_| unavailable())?;
        if html.len() as u64 > MAX_TEMPLATE_BYTES {
            return Ok(false);
        }
        if !html.contains(KIT_HEAD_END) || html.contains(KIT_SCRIPT) {
            return Ok(false);
        }
        fs::create_dir_all(&adapter).map_err(|_| unavailable())?;
        fs::write(adapter.join(ADAPTER_SCRIPT), include_str!("preview_svelte_adapter.js"))
            .map_err(|_| unavailable())?;
        let updated = html.replacen(KIT_HEAD_END, &format!("{KIT_SCRIPT}{KIT_HEAD_END}"), 1);
        let temporary = root.join("src/app.gitvane-preview.html");
        fs::write(&temporary, updated).map_err(|_| unavailable())?;
        fs::rename(&temporary, &template).map_err(|_| unavailable())?;
        return Ok(true);
    }
    let Some(config) = config_path(root)? else { return Ok(false) };
    let original_stem =
        config.file_stem().and_then(|name| name.to_str()).ok_or_else(unavailable)?;
    let extension = config.extension().and_then(|name| name.to_str()).ok_or_else(unavailable)?;
    let original_name = format!("{original_stem}.gitvane-original.{extension}");
    let original = root.join(&original_name);
    if original.exists() {
        return Ok(false);
    }
    fs::create_dir(&adapter).map_err(|_| unavailable())?;
    fs::write(adapter.join(ADAPTER_SCRIPT), include_str!("preview_svelte_adapter.js"))
        .map_err(|_| unavailable())?;
    fs::write(adapter.join(PLUGIN_SCRIPT), include_str!("preview_svelte_plugin.mjs"))
        .map_err(|_| unavailable())?;
    let wrapper = format!(
        "import original from './{original_name}'\nimport gitvane from './{ADAPTER_DIRECTORY}/{PLUGIN_SCRIPT}'\nexport default async (env) => {{ const config = typeof original === 'function' ? await original(env) : await original; return {{ ...config, plugins: [...(config.plugins ?? []), gitvane()] }} }}\n"
    );
    fs::rename(&config, &original).map_err(|_| unavailable())?;
    if fs::write(&config, wrapper).is_err() {
        fs::rename(&original, &config).map_err(|_| unavailable())?;
        return Err(unavailable());
    }
    Ok(true)
}
