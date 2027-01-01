use std::collections::{BTreeMap, BTreeSet};

use engine_git::RevisionBlobSource;
use serde::Serialize;
use shared_errors::{Error, PreviewImageRefusal, Result};
use shared_types::microvm::GuestArchitecture;
use shared_types::preview::{PreviewApproval, PreviewIdentity, PreviewRejection};
use shared_types::preview_recipe::{PreviewRecipe, PreviewRecipeSource};
use shared_types::preview_services::{
    PreviewPlanBuild, PreviewPlanFrontend, PreviewPlanService, PreviewPlanValue,
    PreviewServiceRefusal,
};

use crate::guest_layers::host_architecture;
use crate::preview::PreviewService;
use crate::preview_image_source::{FrontendLine, ci_file, frontend_line};
use crate::preview_recipe::{fingerprint, inferred_builds, parent, read};
use crate::preview_services::{ServiceInputs, service_plan};
use crate::preview_state::preview_state_inputs;

const FRONTEND_LINE_SERVICE: &str = "frontend";
const COMPOSE_EXTENSIONS: [&str; 2] = [".yml", ".yaml"];
const MAX_START_VARIABLES: usize = 60;
const MAX_START_VARIABLE_BYTES: usize = 4096;
const UNFIT_ENVIRONMENT: &str = "its environment cannot be given to the start command";

pub fn image_architecture() -> Result<&'static str> {
    Ok(match host_architecture()? {
        GuestArchitecture::Aarch64 => "arm64",
        GuestArchitecture::X86_64 => "amd64",
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImagePlan {
    pub key: String,
    pub state_sha256: Option<String>,
    pub proposal_sha256: String,
    pub configuration_approved: bool,
    pub images: BTreeMap<String, BTreeSet<String>>,
    pub services: Vec<PreviewPlanService>,
    pub start_script: Option<String>,
    pub secrets: Vec<PreviewPlanValue>,
}

impl PreviewImagePlan {
    pub fn first_refused(&self, refusal: PreviewImageRefusal) -> Error {
        let image = self.images.keys().next().cloned().into_iter().collect();
        Error::PreviewImage { image, refusal }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewCompose {
    pub released: Vec<PreviewPlanValue>,
    pub frontend: Option<PreviewPlanFrontend>,
    pub images: Option<PreviewImagePlan>,
}

#[derive(Clone, Default, Serialize)]
struct PlannedServices {
    services: Vec<PreviewPlanService>,
    refused: Vec<(String, Vec<PreviewServiceRefusal>)>,
    declared: BTreeMap<String, PreviewPlanFrontend>,
    state_sha256: Option<String>,
    line: Option<FrontendLine>,
}

fn compose_services(
    repository_path: &str,
    revision: &str,
    recipe: &PreviewRecipe,
    (scope, root): (&str, &str),
    (dockerfiles, values): (&BTreeMap<String, String>, BTreeMap<String, String>),
) -> Result<PlannedServices> {
    let source = RevisionBlobSource::open(repository_path)?;
    let reader = source.revision(revision)?;
    let rejected = |reason: PreviewRejection| Error::Validation { reason: reason.to_string() };
    let mut found = PlannedServices::default();
    let scripted = recipe.start_script.is_some();
    let builds = inferred_builds(&reader, dockerfiles).map_err(rejected)?;
    let inputs = ServiceInputs { builds, values, script: None };
    let line = frontend_line(&reader, root).map_err(rejected)?;
    found.line = line.filter(|line| recipe.files.contains(&fingerprint(&line.path, &line.text)));
    for file in &recipe.files {
        let script = recipe.start_script.as_ref() == Some(&file.path);
        let composed = !ci_file(&file.path)
            && COMPOSE_EXTENSIONS.iter().any(|extension| file.path.ends_with(extension));
        if !script && !composed {
            continue;
        }
        let text = read(&reader, &file.path)
            .map_err(rejected)?
            .filter(|text| fingerprint(&file.path, text) == *file)
            .ok_or(Error::PreviewProposalStale)?;
        if script {
            continue;
        }
        let planned = service_plan(&reader, parent(&file.path), &text, (&inputs, scripted))
            .map_err(rejected)?;
        let Some(planned) = planned else { continue };
        if planned.files.iter().any(|used| !recipe.files.contains(used)) {
            return Err(Error::PreviewProposalStale);
        }
        found.services.extend(planned.plan.services);
        found.refused.extend(planned.plan.refused);
        for (name, settings) in planned.declared {
            found.declared.entry(name).or_insert(settings);
        }
    }
    found.state_sha256 = preview_state_inputs(&reader, scope, &found.services)?;
    Ok(found)
}

fn named_refusal(startable: &BTreeSet<String>, found: &PlannedServices) -> Result<()> {
    let left_out = found.refused.iter().find(|(name, _)| {
        startable.contains(name) && !found.services.iter().any(|service| service.name == *name)
    });
    match left_out {
        Some((service, reasons)) => Err(Error::PreviewServiceRefused {
            service: service.clone(),
            reason: reasons.iter().map(texts::preview::refusal).collect::<Vec<_>>().join("; "),
        }),
        None => Ok(()),
    }
}

fn share_builds(services: &mut [PreviewPlanService]) {
    let built: BTreeMap<String, PreviewPlanBuild> = services
        .iter()
        .filter_map(|service| Some((service.image.clone(), service.build.clone()?)))
        .collect();
    for service in services {
        if service.build.is_none() {
            service.build = built.get(&service.image).cloned();
        }
    }
}

fn start_variable(name: &str, value: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|character| character.is_ascii_alphanumeric() || character == '_')
        && name.len() + value.len() < MAX_START_VARIABLE_BYTES
}

fn checked_frontend(service: &str, frontend: PreviewPlanFrontend) -> Result<PreviewPlanFrontend> {
    let fits = frontend.environment.len() <= MAX_START_VARIABLES
        && frontend.environment.iter().all(|(name, value)| start_variable(name, value.expose()));
    match fits {
        true => Ok(frontend),
        false => Err(Error::PreviewServiceRefused {
            service: service.to_owned(),
            reason: UNFIT_ENVIRONMENT.to_owned(),
        }),
    }
}

fn with_addresses(
    frontend: Option<PreviewPlanFrontend>,
    line: Option<FrontendLine>,
    services: &[PreviewPlanService],
) -> Option<PreviewPlanFrontend> {
    let published = |wanted: u16| {
        services
            .iter()
            .flat_map(|service| &service.ports)
            .any(|port| port.published == Some(wanted))
    };
    let addresses: Vec<_> = line
        .into_iter()
        .flat_map(|line| line.addresses)
        .filter(|(_, _, port)| published(*port))
        .collect();
    if addresses.is_empty() {
        return frontend;
    }
    let mut frontend = match frontend {
        Some(frontend) => frontend,
        None => {
            PreviewPlanFrontend { environment: Vec::new(), ports: Vec::new(), unset: Vec::new() }
        }
    };
    for (name, value, _) in addresses {
        if !frontend.environment.iter().any(|(held, _)| *held == name) {
            frontend.environment.push((name, PreviewPlanValue::new(value)));
        }
    }
    Some(frontend)
}

pub async fn preview_compose(
    service: &PreviewService,
    repository_path: &str,
    identity: PreviewIdentity,
) -> Result<PreviewCompose> {
    let Some(settings) = service.settings(identity.clone())? else {
        return Ok(PreviewCompose::default());
    };
    let Some(recipe) = settings.proposal.recipe.clone().filter(|recipe| {
        matches!(recipe.source, PreviewRecipeSource::Compose | PreviewRecipeSource::DevContainer)
    }) else {
        return Ok(PreviewCompose::default());
    };
    let startable: BTreeSet<_> = recipe
        .services
        .iter()
        .filter(|held| !held.frontend && held.refusals.is_empty())
        .map(|held| held.name.clone())
        .collect();
    let start_script = recipe.start_script.clone();
    let frontend_name =
        recipe.services.iter().find(|held| held.frontend).map(|held| held.name.clone());
    let choices = service.setup_choices(&identity)?;
    let values = service.released_values(&identity)?;
    let released: Vec<_> = values.values().cloned().map(PreviewPlanValue::new).collect();
    let secrets = released.clone();
    let root = settings.proposal.project_root.clone();
    let PreviewIdentity { repository_identity, provider_repository_id, pull_request_id, revision } =
        identity;
    let scope = format!("{repository_identity}/{provider_repository_id}/{pull_request_id}");
    let key = format!("{scope}/{revision}");
    let path = repository_path.to_owned();
    let mut found = service
        .scheduled_repository(repository_path, move || {
            let inputs = (&choices.dockerfiles, values);
            compose_services(&path, &revision, &recipe, (&scope, &root), inputs)
        })
        .await?;
    named_refusal(&startable, &found)?;
    let frontend = match frontend_name {
        Some(name) => match found.declared.remove(&name) {
            Some(declared) => Some(checked_frontend(&name, declared)?),
            None => None,
        },
        None => None,
    };
    let mut services: Vec<PreviewPlanService> = Vec::new();
    for service in found.services {
        if startable.contains(&service.name)
            && !services.iter().any(|held| held.name == service.name)
        {
            services.push(service);
        }
    }
    share_builds(&mut services);
    let frontend = match with_addresses(frontend, found.line, &services) {
        Some(frontend) => Some(checked_frontend(FRONTEND_LINE_SERVICE, frontend)?),
        None => None,
    };
    let mut images: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for service in &services {
        let fetched = match &service.build {
            Some(build) => build.bases.as_slice(),
            None => std::slice::from_ref(&service.image),
        };
        for image in fetched {
            images.entry(image.clone()).or_default().insert(service.name.clone());
        }
    }
    let images = (!services.is_empty()).then(|| PreviewImagePlan {
        key,
        state_sha256: found.state_sha256,
        configuration_approved: settings.pending_approval() != Some(PreviewApproval::Configuration),
        proposal_sha256: settings.proposal_sha256,
        images,
        services,
        start_script,
        secrets,
    });
    Ok(PreviewCompose { released, frontend, images })
}

pub async fn preview_image_plan(
    service: &PreviewService,
    repository_path: &str,
    identity: PreviewIdentity,
) -> Result<Option<PreviewImagePlan>> {
    Ok(preview_compose(service, repository_path, identity).await?.images)
}
