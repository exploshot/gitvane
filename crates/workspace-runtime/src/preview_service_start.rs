use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use agents::microvm::preview_services::{
    PreviewServicePort, PreviewServicesLaunch, PreviewStateSlot,
};
use agents::microvm::session::InstallGatewayFactory;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{Error, PreviewImageRefusal, Result};
use shared_types::preview::PreviewUnavailable;
use shared_types::preview_images::PreviewImagePin;
use shared_types::preview_services::PREVIEW_SERVICES_VM_DISK_BYTES;
use shared_types::preview_services::{
    PREVIEW_SERVICES_MAX_RESTARTS, PreviewDependencyCondition, PreviewPlanHealthcheck,
    PreviewPlanPart, PreviewPlanService, PreviewPlanSource, PreviewPlanValue,
};
use store::SqlStore;
use store::guest_layer_cache::{GuestLayerCache, PreviewImageRecord};

use crate::agent_run_microvm::{LayerBuildOutput, LayerBuildStopped};
use crate::blocking::run_blocking;
use crate::preview_build::build_tunnel_hosts;
use crate::preview_images::{PreviewImagePlan, image_architecture};
use crate::preview_service_disk::{
    ServiceBuild, ServiceDiskHost, ServiceDiskSources, ServiceImage, build_once, image_document,
};
use crate::preview_setup::secret_value;

const STATE_KEY_DOMAIN: &[u8] = b"gitvane-preview-state-2";
const PREPARE_OPERATION: &str = "preview-service-start";
const PREVIEW_SERVICES_CONTRACT: u32 = 2;
const UNSCRIPTED_SERVICES_CONTRACT: u32 = 1;
const SCRIPT_LEFT_OUT: &str =
    "gitvane: this guest image cannot run start scripts, the start script is left out\n";
const EXEC_TEST: &str = "CMD";
const SHELL_TEST: &str = "CMD-SHELL";
const NO_TEST: &str = "NONE";
const BASE_LAYOUT_PREFIX: &str = "base-";
const SHELL: [&str; 2] = ["/bin/sh", "-c"];
const STOP_SIGNAL: &str = "SIGTERM";
const STOP_SECONDS: u32 = 10;
const DEFAULT_INTERVAL_SECONDS: u64 = 30;
const DEFAULT_TIMEOUT_SECONDS: u64 = 30;
const DEFAULT_RETRIES: u64 = 3;
const MAX_HEALTH_VALUE: u64 = 3600;
const MILLIS_PER_SECOND: u64 = 1000;
const NANOS_PER_MILLI: u64 = 1_000_000;
const MAX_VOLUME_NAME_CHARS: usize = 63;

pub type PreviewServicesPreparation<'a> = Pin<
    Box<
        dyn Future<Output = Result<std::result::Result<PreviewServicesLaunch, PreviewUnavailable>>>
            + Send
            + 'a,
    >,
>;

pub struct PreviewServiceSources {
    pub directory: String,
    pub cache_key: String,
    pub workspace: PathBuf,
    pub hosts: Vec<String>,
    pub output: LayerBuildOutput,
}

pub trait PreviewServiceStarter: Send + Sync {
    fn prepare<'a>(
        &'a self,
        plan: &'a PreviewImagePlan,
        sources: PreviewServiceSources,
        stopped: LayerBuildStopped,
    ) -> PreviewServicesPreparation<'a>;
}

pub(crate) struct UnavailableServiceStarter;

impl PreviewServiceStarter for UnavailableServiceStarter {
    fn prepare<'a>(
        &'a self,
        _plan: &'a PreviewImagePlan,
        _sources: PreviewServiceSources,
        _stopped: LayerBuildStopped,
    ) -> PreviewServicesPreparation<'a> {
        Box::pin(async { Ok(Err(PreviewUnavailable::ServiceGuestImage)) })
    }
}

pub(crate) struct NativeServiceStarter {
    pub data_dir: PathBuf,
    pub resource_dir: PathBuf,
    pub store: Arc<SqlStore>,
    pub install_gateways: Arc<InstallGatewayFactory>,
}

struct Prepared {
    images: Vec<ServiceImage>,
    bases: Vec<ServiceImage>,
    builds: Vec<ServiceBuild>,
    documents: BTreeMap<String, Value>,
}

fn fetched_pin<'a>(
    cache: &GuestLayerCache,
    record: &'a PreviewImageRecord,
    (image, architecture): (&str, &str),
) -> Result<Option<&'a PreviewImagePin>> {
    let held =
        record.pins.iter().find(|pin| pin.image == image && pin.architecture == architecture);
    let Some(pin) = held else { return Ok(None) };
    for blob in pin.blobs() {
        if !cache.preview_blob_on_disk(blob)? {
            return Ok(None);
        }
    }
    Ok(Some(pin))
}

fn downloaded(
    data_dir: &Path,
    plan: &PreviewImagePlan,
) -> Result<std::result::Result<Prepared, PreviewUnavailable>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let Some(record) = cache
        .preview_images(&plan.key)?
        .filter(|record| record.proposal_sha256 == plan.proposal_sha256)
    else {
        return Ok(Err(PreviewUnavailable::ServiceImages));
    };
    let architecture = image_architecture()?;
    let fetched = |image: &str| fetched_pin(&cache, &record, (image, architecture));
    let mut prepared = Prepared {
        images: Vec::new(),
        bases: Vec::new(),
        builds: Vec::new(),
        documents: BTreeMap::new(),
    };
    let mut layouts: BTreeMap<&str, String> = BTreeMap::new();
    for service in &plan.services {
        let Some(build) = &service.build else {
            let Some(pin) = fetched(service.image.as_str())? else {
                return Ok(Err(PreviewUnavailable::ServiceImages));
            };
            let document = image_document(&cache, pin, &pin.config)?;
            prepared.documents.insert(service.name.clone(), document);
            prepared.images.push(ServiceImage { service: service.name.clone(), pin: pin.clone() });
            continue;
        };
        let mut bases = Vec::new();
        for base in &build.bases {
            let Some(pin) = fetched(base.as_str())? else {
                return Ok(Err(PreviewUnavailable::ServiceImages));
            };
            let next = format!("{BASE_LAYOUT_PREFIX}{}", layouts.len());
            let layout = layouts.entry(base).or_insert_with(|| {
                prepared.bases.push(ServiceImage { service: next.clone(), pin: pin.clone() });
                next
            });
            bases.push((base.clone(), layout.clone()));
        }
        let service = service.name.clone();
        let build = build.clone();
        prepared.builds.push(ServiceBuild { service, same: Vec::new(), build, bases });
    }
    prepared.builds = build_once(std::mem::take(&mut prepared.builds));
    Ok(Ok(prepared))
}

fn tunneled(workspace: &Path, builds: &[ServiceBuild], hosts: &[String]) -> Result<Vec<String>> {
    let definitions: Vec<_> = builds.iter().map(|held| &held.build).collect();
    build_tunnel_hosts(workspace, &definitions, hosts).map_err(|reason| {
        let service =
            builds.iter().map(|held| held.service.as_str()).collect::<Vec<_>>().join(", ");
        Error::PreviewServiceRefused { service, reason: reason.to_owned() }
    })
}

fn planned(
    services: &[PreviewPlanService],
    documents: &BTreeMap<String, Value>,
    configs: &BTreeMap<String, Value>,
    ((contract, on_request), secrets): ((u32, bool), &[PreviewPlanValue]),
) -> Result<Vec<u8>> {
    let configured = services
        .iter()
        .map(|service| {
            let document = match configs.get(&service.name) {
                Some(config) => json!({"config": config}),
                None => documents.get(&service.name).cloned().ok_or_else(|| unreadable(service))?,
            };
            Ok((service, document))
        })
        .collect::<Result<Vec<_>>>()?;
    guest_service_plan(&configured, (contract, on_request), secrets)
}

impl PreviewServiceStarter for NativeServiceStarter {
    fn prepare<'a>(
        &'a self,
        plan: &'a PreviewImagePlan,
        sources: PreviewServiceSources,
        stopped: LayerBuildStopped,
    ) -> PreviewServicesPreparation<'a> {
        Box::pin(async move {
            let PreviewServiceSources { directory, cache_key, workspace, hosts, output } = sources;
            let manifest = crate::guest_layers::base_manifest(&self.data_dir)?;
            let contract = match manifest.preview_services() {
                Some(held @ (UNSCRIPTED_SERVICES_CONTRACT | PREVIEW_SERVICES_CONTRACT)) => held,
                _ => return Ok(Err(PreviewUnavailable::ServiceGuestImage)),
            };
            let scripted = contract == PREVIEW_SERVICES_CONTRACT;
            if !scripted && plan.services.iter().any(|service| !service.open.is_empty()) {
                return Ok(Err(PreviewUnavailable::ServiceScriptImage));
            }
            let script = plan.start_script.clone().filter(|_| scripted);
            if script.is_none() && plan.start_script.is_some() {
                output(SCRIPT_LEFT_OUT.as_bytes());
            }
            let data_dir = self.data_dir.clone();
            let held = plan.clone();
            let prepared =
                run_blocking(PREPARE_OPERATION, move || downloaded(&data_dir, &held)).await?;
            let Prepared { images, bases, builds, documents } = match prepared {
                Ok(prepared) => prepared,
                Err(reason) => return Ok(Err(reason)),
            };
            let names = plan.services.iter().map(|service| service.name.clone()).collect();
            let hosts = match builds.is_empty() {
                true => Vec::new(),
                false => hosts,
            };
            let (builds, workspace, hosts, tunnels) = run_blocking(PREPARE_OPERATION, move || {
                let tunnels = tunneled(&workspace, &builds, &hosts)?;
                Ok((builds, workspace, hosts, tunnels))
            })
            .await?;
            let ports = published_ports(&plan.services);
            let host = ServiceDiskHost {
                resource_dir: self.resource_dir.clone(),
                data_dir: self.data_dir.clone(),
                store: Arc::clone(&self.store),
                gateway: (self.install_gateways)(&hosts, &tunnels)?,
            };
            let sources =
                ServiceDiskSources { images, bases, builds, tunnels, cache_key, workspace, output };
            let disk = host.service_disk(sources, stopped).await?;
            let start = (contract, script.is_some());
            let start = (start, plan.secrets.as_slice());
            let guest_plan = planned(&plan.services, &documents, &disk.configs, start)?;
            let versions: Vec<_> = std::iter::once(manifest.rootfs_sha256())
                .chain(manifest.layers().iter().map(|layer| layer.sha256()))
                .collect();
            let machine = (versions.join(":"), disk.identity.as_bytes());
            let state = preview_state_key(plan, machine, &guest_plan)
                .map(|key| PreviewStateSlot { app_data: self.data_dir.clone(), key });
            let disk = disk.layer;
            let plan = guest_plan;
            Ok(Ok(PreviewServicesLaunch { disk, plan, names, directory, ports, state, script }))
        })
    }
}

pub fn preview_state_key(
    plan: &PreviewImagePlan,
    (versions, disk): (String, &[u8]),
    guest_plan: &[u8],
) -> Option<String> {
    let files = plan.state_sha256.as_ref()?;
    let size = PREVIEW_SERVICES_VM_DISK_BYTES.to_be_bytes();
    let mut digest = Sha256::new();
    for part in [
        STATE_KEY_DOMAIN,
        files.as_bytes(),
        plan.proposal_sha256.as_bytes(),
        versions.as_bytes(),
        disk,
        guest_plan,
        &size,
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    Some(format!("{:x}", digest.finalize()))
}

fn published_ports(services: &[PreviewPlanService]) -> Vec<PreviewServicePort> {
    services
        .iter()
        .flat_map(|service| {
            service.ports.iter().filter_map(|port| {
                Some(PreviewServicePort { service: service.name.clone(), port: port.published? })
            })
        })
        .collect()
}

fn unreadable(service: &PreviewPlanService) -> Error {
    Error::PreviewImage { image: service.image.clone(), refusal: PreviewImageRefusal::Malformed }
}

fn words(service: &PreviewPlanService, value: Option<&Value>) -> Result<Vec<String>> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|word| word.as_str().map(str::to_owned).ok_or_else(|| unreadable(service)))
            .collect(),
        Some(_) => Err(unreadable(service)),
    }
}

fn text<'a>(config: &'a Value, key: &str) -> Option<&'a str> {
    config.get(key).and_then(Value::as_str).filter(|value| !value.is_empty())
}

fn exposed(values: &[PreviewPlanValue]) -> impl Iterator<Item = String> + '_ {
    values.iter().map(|value| value.expose().to_owned())
}

fn arguments(service: &PreviewPlanService, config: &Value) -> Result<Vec<String>> {
    let command = service.command.as_deref().map(|command| exposed(command).collect::<Vec<_>>());
    let mut arguments = match &service.entrypoint {
        Some(entrypoint) => exposed(entrypoint).collect(),
        None => words(service, config.get("Entrypoint"))?,
    };
    match command {
        Some(command) => arguments.extend(command),
        None if service.entrypoint.is_none() => {
            arguments.extend(words(service, config.get("Cmd"))?);
        }
        None => {}
    }
    if arguments.is_empty() {
        return Err(Error::PreviewServiceFailed { service: service.name.clone() });
    }
    Ok(arguments)
}

fn environment(service: &PreviewPlanService, config: &Value) -> Result<Map<String, Value>> {
    let mut environment = Map::new();
    for entry in words(service, config.get("Env"))? {
        let (name, value) = entry.split_once('=').ok_or_else(|| unreadable(service))?;
        environment.insert(name.to_owned(), value.into());
    }
    for (name, value) in &service.environment {
        environment.insert(name.clone(), value.expose().into());
    }
    Ok(environment)
}

fn test_arguments(test: Vec<String>) -> Option<Vec<String>> {
    let (kind, rest) = test.split_first()?;
    match kind.as_str() {
        NO_TEST => None,
        EXEC_TEST => Some(rest.to_vec()),
        SHELL_TEST => Some(SHELL.map(str::to_owned).into_iter().chain(rest.to_vec()).collect()),
        _ => Some(test),
    }
}

fn seconds(millis: Option<u64>, fallback: u64) -> u64 {
    match millis {
        Some(millis) => millis.div_ceil(MILLIS_PER_SECOND).min(MAX_HEALTH_VALUE),
        None => fallback,
    }
}

fn health(service: &PreviewPlanService, config: &Value) -> Result<Value> {
    let image = config.get("Healthcheck");
    let millis = |key: &str| {
        image?.get(key)?.as_u64().filter(|nanos| *nanos > 0).map(|nanos| nanos / NANOS_PER_MILLI)
    };
    let compose = service.healthcheck.as_ref();
    let test = match compose {
        Some(check) => exposed(&check.test).collect(),
        None => words(service, image.and_then(|image| image.get("Test")))?,
    };
    let Some(arguments) = test_arguments(test) else { return Ok(Value::Null) };
    let chosen = |own: fn(&PreviewPlanHealthcheck) -> Option<u64>, key: &str| {
        compose.and_then(own).or_else(|| millis(key))
    };
    let retries = compose
        .and_then(|check| check.retries)
        .map(u64::from)
        .or_else(|| image?.get("Retries")?.as_u64().filter(|retries| *retries > 0));
    let retries = match retries {
        Some(retries) => retries.clamp(1, MAX_HEALTH_VALUE),
        None => DEFAULT_RETRIES,
    };
    let interval = chosen(|check| check.interval_millis, "Interval");
    let timeout = chosen(|check| check.timeout_millis, "Timeout");
    let start_period = chosen(|check| check.start_period_millis, "StartPeriod");
    Ok(json!({
        "arguments": arguments,
        "interval": seconds(interval, DEFAULT_INTERVAL_SECONDS).max(1),
        "timeout": seconds(timeout, DEFAULT_TIMEOUT_SECONDS).max(1),
        "retries": retries,
        "startPeriod": seconds(start_period, 0),
    }))
}

fn ports(service: &PreviewPlanService, config: &Value) -> Vec<Value> {
    let port =
        |container: u16, published: u16| json!({"container": container, "published": published});
    if !service.ports.is_empty() {
        return service
            .ports
            .iter()
            .map(|held| match held.published {
                Some(published) => port(held.container, published),
                None => port(held.container, 0),
            })
            .collect();
    }
    let mut declared: Vec<u16> = config
        .get("ExposedPorts")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys)
        .filter_map(|name| name.strip_suffix("/tcp")?.parse().ok())
        .filter(|number| *number > 0)
        .collect();
    declared.sort_unstable();
    declared.into_iter().map(|container| port(container, 0)).collect()
}

fn mounts(service: &PreviewPlanService) -> Vec<Value> {
    service
        .mounts
        .iter()
        .enumerate()
        .map(|(index, mount)| {
            let (kind, source) = match &mount.source {
                PreviewPlanSource::Volume(name) => ("volume", name.clone()),
                PreviewPlanSource::Anonymous => (
                    "volume",
                    format!("anonymous-{index}-{}", service.name)
                        .chars()
                        .take(MAX_VOLUME_NAME_CHARS)
                        .collect(),
                ),
                PreviewPlanSource::Repository(path) => ("workspace", path.clone()),
                PreviewPlanSource::Memory => ("temporary", String::new()),
            };
            json!({
                "kind": kind,
                "source": source,
                "target": mount.target,
                "writable": !mount.read_only,
            })
        })
        .collect()
}

fn open(service: &PreviewPlanService) -> Map<String, Value> {
    let part = |part: &PreviewPlanPart| match part {
        PreviewPlanPart::Text(text) => json!(text.expose()),
        PreviewPlanPart::Variable(name) => {
            json!({"name": name, "secret": secret_value(name)})
        }
    };
    service
        .open
        .iter()
        .map(|(name, parts)| (name.clone(), parts.iter().map(part).collect()))
        .collect()
}

fn mentions(value: &Value, wanted: &str) -> bool {
    match value {
        Value::String(text) => text.contains(wanted),
        Value::Array(list) => list.iter().any(|entry| mentions(entry, wanted)),
        Value::Object(map) => map.values().any(|entry| mentions(entry, wanted)),
        _ => false,
    }
}

pub fn guest_service_plan(
    services: &[(&PreviewPlanService, Value)],
    (contract, on_request): (u32, bool),
    secrets: &[PreviewPlanValue],
) -> Result<Vec<u8>> {
    let runs = |name: &str| services.iter().any(|(service, _)| service.name == name);
    let planned = services
        .iter()
        .map(|(service, document)| {
            let config = match document.get("config") {
                Some(config) => config,
                None => &Value::Null,
            };
            let directory = match (&service.working_directory, text(config, "WorkingDir")) {
                (Some(directory), _) => directory.as_str(),
                (None, Some(directory)) => directory,
                (None, None) => "/",
            };
            let user = match (&service.user, text(config, "User")) {
                (Some(user), _) => user.as_str(),
                (None, Some(user)) => user,
                (None, None) => "",
            };
            let after: Vec<_> = service
                .depends_on
                .iter()
                .filter(|dependency| runs(&dependency.service))
                .map(|dependency| {
                    let condition = match dependency.condition {
                        PreviewDependencyCondition::Started => "started",
                        PreviewDependencyCondition::Healthy => "healthy",
                        PreviewDependencyCondition::Completed => "completed",
                    };
                    json!({"service": dependency.service, "condition": condition})
                })
                .collect();
            let mut aliases: Vec<_> =
                service.aliases.iter().filter(|alias| **alias != service.name).collect();
            aliases.dedup();
            let mut entry = json!({
                "name": service.name,
                "built": service.build.is_some(),
                "arguments": arguments(service, config)?,
                "environment": environment(service, config)?,
                "aliases": aliases,
                "directory": directory,
                "user": user,
                "ports": ports(service, config),
                "mounts": mounts(service),
                "after": after,
                "health": health(service, config)?,
                "memory": service.memory_bytes,
                "stopSignal": STOP_SIGNAL,
                "stopSeconds": STOP_SECONDS,
                "restarts": PREVIEW_SERVICES_MAX_RESTARTS,
            });
            if on_request && !service.open.is_empty() {
                entry["open"] = open(service).into();
            }
            Ok(entry)
        })
        .collect::<Result<Vec<_>>>()?;
    let used: Vec<_> = secrets
        .iter()
        .map(PreviewPlanValue::expose)
        .filter(|secret| !secret.is_empty())
        .filter(|secret| planned.iter().any(|entry| mentions(entry, secret)))
        .collect();
    let mut plan = json!({"version": contract, "services": planned});
    if contract == PREVIEW_SERVICES_CONTRACT && !used.is_empty() {
        plan["secrets"] = used.into();
    }
    if on_request {
        let built = services.iter().filter(|(service, _)| service.build.is_some());
        plan["onRequest"] = true.into();
        plan["tags"] = built.map(|(service, _)| Value::from(service.image.clone())).collect();
    }
    Ok(plan.to_string().into_bytes())
}
