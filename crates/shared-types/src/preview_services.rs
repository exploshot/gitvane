use serde::{Deserialize, Serialize};

pub const PREVIEW_SERVICES_VM_MEMORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const PREVIEW_SERVICES_VM_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const PREVIEW_SERVICES_FRONTEND_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
const PREVIEW_SERVICES_MEMORY_TIERS: [(u64, u64); 2] =
    [(32 * 1_000_000_000, 8 * 1024 * 1024 * 1024), (16 * 1_000_000_000, 6 * 1024 * 1024 * 1024)];
const PREVIEW_SERVICES_WIDE_FRONTEND_FROM_BYTES: u64 = 6 * 1024 * 1024 * 1024;

pub fn preview_services_vm_memory_bytes(host_bytes: Option<u64>) -> u64 {
    let tier = PREVIEW_SERVICES_MEMORY_TIERS
        .iter()
        .find(|(from, _)| host_bytes.is_some_and(|bytes| bytes >= *from));
    match tier {
        Some((_, size)) => *size,
        None => PREVIEW_SERVICES_VM_MEMORY_BYTES,
    }
}
pub const PREVIEW_SERVICES_MAX_PROCESSES: u32 = 2048;
pub const PREVIEW_SERVICES_MAX_RESTARTS: u32 = 3;
pub const MAX_PREVIEW_PLAN_ENTRIES: usize = 256;
pub const MAX_PREVIEW_PUBLISHED_PORTS: usize = 32;
pub const MAX_PREVIEW_PLAN_VALUE_BYTES: usize = 8 * 1024;

const HIDDEN: &str = "<hidden>";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PreviewPlanValue(String);

impl PreviewPlanValue {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for PreviewPlanValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(HIDDEN)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewServiceRefusal {
    Privileged,
    HostNamespace,
    Devices,
    ContainerSocket,
    OutsideRepository,
    Platform,
    Swarm,
    Extends,
    Include,
    External,
    RemoteBuild,
    MissingDockerfile(String),
    UnresolvedBaseImage(String),
    BuildSecret,
    NoImage,
    Profile,
    MissingEnvironmentFile,
    DependencyUnavailable,
    DependencyCycle,
    OverLimit,
    Unreadable,
    MissingVariable(String),
    UnsupportedSetting(String),
}

impl std::fmt::Display for PreviewServiceRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Privileged => "privileged containers are not allowed",
            Self::HostNamespace => "the host network and host namespaces are not allowed",
            Self::Devices => "devices are not available",
            Self::ContainerSocket => "the container socket is not available",
            Self::OutsideRepository => "it mounts a path outside the repository",
            Self::Platform => "only Linux images for this computer's architecture can run",
            Self::Swarm => "swarm deployment settings are not supported",
            Self::Extends => "extends is not supported",
            Self::Include => "include is not supported",
            Self::External => "it needs a volume or network that exists outside the file",
            Self::MissingDockerfile(path) => {
                return write!(formatter, "the repository has no {path}");
            }
            Self::UnresolvedBaseImage(image) => {
                return write!(formatter, "the base image {image} cannot be fetched by name");
            }
            Self::BuildSecret => "its build needs a secret or an SSH key",
            Self::RemoteBuild => "remote build contexts are not supported",
            Self::NoImage => "no image is named",
            Self::MissingEnvironmentFile => "a file named in env_file is not in the repository",
            Self::Profile => "it belongs to a profile that is not started by default",
            Self::DependencyUnavailable => "a service it needs cannot start",
            Self::DependencyCycle => "its dependencies form a circle",
            Self::OverLimit => "it exceeds the limits of the preview",
            Self::Unreadable => "its settings cannot be read",
            Self::MissingVariable(name) => {
                return write!(formatter, "the variable {name} has no value in the repository");
            }
            Self::UnsupportedSetting(name) => {
                return write!(formatter, "the setting {name} is not supported");
            }
        };
        formatter.write_str(text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewDependencyCondition {
    Started,
    Healthy,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewPlanDependency {
    pub service: String,
    pub condition: PreviewDependencyCondition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewPlanHealthcheck {
    pub test: Vec<PreviewPlanValue>,
    pub interval_millis: Option<u64>,
    pub timeout_millis: Option<u64>,
    pub start_period_millis: Option<u64>,
    pub retries: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewPlanPort {
    pub container: u16,
    pub published: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewPlanSource {
    Volume(String),
    Anonymous,
    Repository(String),
    Memory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewPlanMount {
    pub source: PreviewPlanSource,
    pub target: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewPlanBuild {
    pub context: String,
    pub dockerfile: String,
    pub args: Vec<(String, PreviewPlanValue)>,
    pub target: Option<String>,
    pub bases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewPlanPart {
    Text(PreviewPlanValue),
    Variable(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewPlanService {
    pub name: String,
    pub aliases: Vec<String>,
    pub image: String,
    pub build: Option<PreviewPlanBuild>,
    pub entrypoint: Option<Vec<PreviewPlanValue>>,
    pub command: Option<Vec<PreviewPlanValue>>,
    pub environment: Vec<(String, PreviewPlanValue)>,
    #[serde(default)]
    pub open: Vec<(String, Vec<PreviewPlanPart>)>,
    pub working_directory: Option<String>,
    pub user: Option<String>,
    pub depends_on: Vec<PreviewPlanDependency>,
    pub healthcheck: Option<PreviewPlanHealthcheck>,
    pub ports: Vec<PreviewPlanPort>,
    pub mounts: Vec<PreviewPlanMount>,
    pub networks: Vec<String>,
    pub memory_bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PreviewPlanFrontend {
    pub environment: Vec<(String, PreviewPlanValue)>,
    pub ports: Vec<PreviewPlanPort>,
    pub unset: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewServiceLimits {
    pub vm_memory_bytes: u64,
    pub vm_disk_bytes: u64,
    pub services_memory_bytes: u64,
    pub processes: u32,
    pub restarts: u32,
}

impl PreviewServiceLimits {
    pub fn for_host_memory(host_bytes: Option<u64>) -> Self {
        let vm_memory_bytes = preview_services_vm_memory_bytes(host_bytes);
        let frontend = match vm_memory_bytes >= PREVIEW_SERVICES_WIDE_FRONTEND_FROM_BYTES {
            true => 2 * PREVIEW_SERVICES_FRONTEND_MEMORY_BYTES,
            false => PREVIEW_SERVICES_FRONTEND_MEMORY_BYTES,
        };
        Self {
            vm_memory_bytes,
            vm_disk_bytes: PREVIEW_SERVICES_VM_DISK_BYTES,
            services_memory_bytes: vm_memory_bytes - frontend,
            processes: PREVIEW_SERVICES_MAX_PROCESSES,
            restarts: PREVIEW_SERVICES_MAX_RESTARTS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewServicePlan {
    pub services: Vec<PreviewPlanService>,
    pub refused: Vec<(String, Vec<PreviewServiceRefusal>)>,
    pub limits: PreviewServiceLimits,
}
