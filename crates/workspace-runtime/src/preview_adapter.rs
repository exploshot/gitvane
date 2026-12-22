use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use shared_errors::{Error, PreviewSourceUnavailableReason, Result};
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_INSTANCES, MAX_PREVIEW_ADAPTER_MESSAGE_BYTES, PreviewAdapterSnapshot,
    PreviewAdapterStatus, PreviewMappingEvidence, PreviewRenderedInstance, PreviewSourceLocation,
    validate_preview_path,
};

use crate::preview_mapping::{REACT_ADAPTER, SVELTE_ADAPTER, VUE_ADAPTER, renders};

pub const PREVIEW_ADAPTER_CHANNEL: &str = "gitvanePreview";
const FILES_EVENT: &str = "gitvane-preview-files";
const FOCUS_EVENT: &str = "gitvane-preview-focus";
const ADAPTER_SCRIPT: &str = include_str!("preview_adapter.js");
const INVALID_REPORT: &str = "the preview page sent an invalid component report";
const FAILED_REPORT: &str = "the components of the preview page could not be read";
const INVALID_SOURCES: &str = "invalid preview source paths";
const MAX_SOURCE_PATHS: usize = 256;
const FIRST_POSITION: u32 = 1;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Framework {
    React,
    Vue,
    Svelte,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum PageState {
    Waiting,
    Mapped,
    Unsupported,
    Failed,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageInstance {
    id: u32,
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageReport {
    state: PageState,
    adapter: Option<Framework>,
    instances: Vec<PageInstance>,
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn project_paths<'a>(
    source_prefix: &'a str,
    changed: &'a [String],
) -> impl Iterator<Item = &'a str> {
    changed.iter().filter_map(move |path| path.strip_prefix(source_prefix))
}

pub fn adapter_script() -> String {
    let config = json!({
        "channel": PREVIEW_ADAPTER_CHANNEL,
        "filesEvent": FILES_EVENT,
        "focusEvent": FOCUS_EVENT,
        "instanceLimit": MAX_PREVIEW_ADAPTER_INSTANCES,
    });
    format!("({ADAPTER_SCRIPT})({config})")
}

fn dispatch_script(event: &str, detail: &Value) -> String {
    format!("window.dispatchEvent(new CustomEvent('{event}',{{detail:{detail}}}))")
}

pub fn files_script(source_prefix: &str, changed: &[String]) -> String {
    let rendered: Vec<&str> = project_paths(source_prefix, changed)
        .filter(|path| {
            [REACT_ADAPTER, VUE_ADAPTER, SVELTE_ADAPTER]
                .iter()
                .any(|adapter| renders(Some(adapter), path))
        })
        .collect();
    dispatch_script(FILES_EVENT, &json!(rendered))
}

pub fn focus_script(instance_id: &str) -> String {
    dispatch_script(FOCUS_EVENT, &json!(instance_id))
}

pub fn snapshot_without_instances(status: PreviewAdapterStatus) -> PreviewAdapterSnapshot {
    PreviewAdapterSnapshot {
        status,
        adapter_name: None,
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    }
}

pub fn read_report(
    message: &str,
    source_prefix: &str,
    changed: &[String],
) -> Result<PreviewAdapterSnapshot> {
    if message.len() > MAX_PREVIEW_ADAPTER_MESSAGE_BYTES {
        return Err(invalid(INVALID_REPORT));
    }
    let report: PageReport = serde_json::from_str(message).map_err(|_| invalid(INVALID_REPORT))?;
    let status = match report.state {
        PageState::Waiting => PreviewAdapterStatus::Absent,
        PageState::Mapped => PreviewAdapterStatus::Available,
        PageState::Unsupported => PreviewAdapterStatus::Unsupported,
        PageState::Failed => return Err(invalid(FAILED_REPORT)),
    };
    let mapped = status == PreviewAdapterStatus::Available;
    if mapped != report.adapter.is_some()
        || (!mapped && !report.instances.is_empty())
        || report.instances.len() > MAX_PREVIEW_ADAPTER_INSTANCES
    {
        return Err(invalid(INVALID_REPORT));
    }
    let known: BTreeSet<&str> = project_paths(source_prefix, changed).collect();
    let instances = report
        .instances
        .into_iter()
        .filter(|instance| known.contains(instance.path.as_str()))
        .map(|instance| PreviewRenderedInstance {
            instance_id: instance.id.to_string(),
            source: PreviewSourceLocation {
                path: instance.path,
                line: FIRST_POSITION,
                column: FIRST_POSITION,
                evidence: PreviewMappingEvidence::RuntimeComponent,
            },
            root_id: None,
        })
        .collect();
    let adapter_name = report.adapter.map(|framework| {
        match framework {
            Framework::React => REACT_ADAPTER,
            Framework::Vue => VUE_ADAPTER,
            Framework::Svelte => SVELTE_ADAPTER,
        }
        .to_owned()
    });
    Ok(PreviewAdapterSnapshot { adapter_name, instances, ..snapshot_without_instances(status) })
}

fn source_io_error(path: PathBuf, error: &std::io::Error) -> Error {
    let reason = match error.kind() {
        ErrorKind::NotFound => PreviewSourceUnavailableReason::NotFound,
        ErrorKind::PermissionDenied => PreviewSourceUnavailableReason::PermissionDenied,
        _ => PreviewSourceUnavailableReason::Other,
    };
    Error::PreviewSourceUnavailable { path, reason }
}

pub fn existing_source_paths(root: &Path, paths: &[String]) -> Result<Vec<String>> {
    if paths.len() > MAX_SOURCE_PATHS {
        return Err(invalid(INVALID_SOURCES));
    }
    let root = root
        .canonicalize()
        .map_err(|_| Error::RepositoryPathUnavailable { path: root.to_path_buf() })?;
    let mut sources = Vec::new();
    for path in paths {
        validate_preview_path(path).map_err(|_| invalid(INVALID_SOURCES))?;
        let requested = root.join(path);
        let source =
            requested.canonicalize().map_err(|error| source_io_error(requested, &error))?;
        if !source.starts_with(&root) || !source.is_file() {
            return Err(invalid(INVALID_SOURCES));
        }
        if !sources.contains(path) {
            sources.push(path.clone());
        }
    }
    Ok(sources)
}
