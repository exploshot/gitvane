use std::collections::{BTreeMap, BTreeSet};

use git_engine::RevisionBlobSource;
use shared_errors::{Error, PreviewImageRefusal, Result};
use shared_types::microvm::GuestArchitecture;
use shared_types::preview::{PreviewApproval, PreviewIdentity, PreviewRejection};
use shared_types::preview_recipe::{PreviewRecipe, PreviewRecipeSource};
use shared_types::preview_services::{PreviewPlanService, PreviewServiceRefusal};

use crate::guest_layers::host_architecture;
use crate::preview::PreviewService;
use crate::preview_recipe::{fingerprint, parent, read};
use crate::preview_services::service_plan;

const COMPOSE_EXTENSIONS: [&str; 2] = [".yml", ".yaml"];

pub fn image_architecture() -> Result<&'static str> {
    Ok(match host_architecture()? {
        GuestArchitecture::Aarch64 => "arm64",
        GuestArchitecture::X86_64 => "amd64",
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImagePlan {
    pub key: String,
    pub proposal_sha256: String,
    pub configuration_approved: bool,
    pub images: BTreeMap<String, BTreeSet<String>>,
    pub services: Vec<PreviewPlanService>,
}

impl PreviewImagePlan {
    pub fn first_refused(&self, refusal: PreviewImageRefusal) -> Error {
        let image = self.images.keys().next().cloned().into_iter().collect();
        Error::PreviewImage { image, refusal }
    }
}

type PlannedServices = (Vec<PreviewPlanService>, Vec<(String, Vec<PreviewServiceRefusal>)>);

fn compose_images(
    repository_path: &str,
    revision: &str,
    recipe: &PreviewRecipe,
) -> Result<PlannedServices> {
    let source = RevisionBlobSource::open(repository_path)?;
    let reader = source.revision(revision)?;
    let rejected = |reason: PreviewRejection| Error::Validation { reason: reason.to_string() };
    let mut services = Vec::new();
    let mut refused = Vec::new();
    for file in &recipe.files {
        if !COMPOSE_EXTENSIONS.iter().any(|extension| file.path.ends_with(extension)) {
            continue;
        }
        let text = read(&reader, &file.path)
            .map_err(rejected)?
            .filter(|text| fingerprint(&file.path, text) == *file)
            .ok_or(Error::PreviewProposalStale)?;
        let planned = service_plan(&reader, parent(&file.path), &text).map_err(rejected)?;
        let Some(planned) = planned else { continue };
        if planned.files.iter().any(|used| !recipe.files.contains(used)) {
            return Err(Error::PreviewProposalStale);
        }
        services.extend(planned.plan.services);
        refused.extend(planned.plan.refused);
    }
    Ok((services, refused))
}

fn named_refusal(
    startable: &BTreeSet<String>,
    (services, refused): &PlannedServices,
) -> Result<()> {
    let left_out = refused.iter().find(|(name, _)| {
        startable.contains(name) && !services.iter().any(|service| service.name == *name)
    });
    match left_out {
        Some((service, reasons)) => Err(Error::PreviewServiceRefused {
            service: service.clone(),
            reason: reasons.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "),
        }),
        None => Ok(()),
    }
}

pub async fn preview_image_plan(
    service: &PreviewService,
    repository_path: &str,
    identity: PreviewIdentity,
) -> Result<Option<PreviewImagePlan>> {
    let Some(settings) = service.settings(identity.clone())? else { return Ok(None) };
    let Some(recipe) = settings.proposal.recipe.clone().filter(|recipe| {
        matches!(recipe.source, PreviewRecipeSource::Compose | PreviewRecipeSource::DevContainer)
    }) else {
        return Ok(None);
    };
    let startable: BTreeSet<_> = recipe
        .services
        .iter()
        .filter(|held| !held.frontend && held.refusals.is_empty())
        .map(|held| held.name.clone())
        .collect();
    let path = repository_path.to_owned();
    let revision = identity.revision.clone();
    let found = service
        .scheduled_repository(repository_path, move || compose_images(&path, &revision, &recipe))
        .await?;
    named_refusal(&startable, &found)?;
    let mut images: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut services: Vec<PreviewPlanService> = Vec::new();
    for service in found.0 {
        if startable.contains(&service.name)
            && !services.iter().any(|held| held.name == service.name)
        {
            images.entry(service.image.clone()).or_default().insert(service.name.clone());
            services.push(service);
        }
    }
    if images.is_empty() {
        return Ok(None);
    }
    let PreviewIdentity { repository_identity, provider_repository_id, pull_request_id, revision } =
        identity;
    Ok(Some(PreviewImagePlan {
        key: format!("{repository_identity}/{provider_repository_id}/{pull_request_id}/{revision}"),
        configuration_approved: settings.pending_approval() != Some(PreviewApproval::Configuration),
        proposal_sha256: settings.proposal_sha256,
        images,
        services,
    }))
}
