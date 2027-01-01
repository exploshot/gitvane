use shared_types::preview_images::{PreviewImageStatus, PreviewImagesState};
use shared_types::preview_recipe::{PreviewRecipe, PreviewRecipeService, PreviewRecipeSource};
use shared_types::preview_services::PreviewServiceRefusal;

use crate::copy;

const LIST_SEPARATOR: &str = ", ";
const DETAIL_SEPARATOR: &str = "; ";
const DEVCONTAINER_FILE: &str = "devcontainer.json";
const FLAKE_FILE: &str = "flake.nix";
const BYTES_PER_MEGABYTE: u64 = 1024 * 1024;
const SHORT_DIGEST_CHARS: usize = 12;

pub fn recipe(recipe: &PreviewRecipe) -> Vec<String> {
    let files = recipe.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>();
    let source = source(recipe.source);
    let mut lines = vec![match files.is_empty() {
        true => copy::preview_recipe_source(source),
        false => copy::preview_recipe_source_files(source, files.join(LIST_SEPARATOR)),
    }];
    let planned =
        matches!(recipe.source, PreviewRecipeSource::Compose | PreviewRecipeSource::DevContainer);
    lines.extend(recipe.services.iter().map(|named| service(named, planned)));
    lines.extend(list(&recipe.entries).map(copy::preview_recipe_entries));
    lines.extend(recipe.start_script.iter().map(copy::preview_recipe_start_script));
    if recipe.services.iter().any(|service| !service.frontend) {
        lines.push(copy::PREVIEW_RECIPE_SERVICES_START.to_owned());
    }
    lines.extend(recipe.unreadable.iter().map(copy::preview_recipe_unreadable));
    lines
}

pub fn images(state: &PreviewImagesState) -> Vec<String> {
    let hosts = state.hosts.join(LIST_SEPARATOR);
    let hosts = match state.approved {
        true => copy::preview_registry_hosts_approved(hosts),
        false => copy::preview_registry_hosts_open(hosts),
    };
    state.images.iter().map(image).chain([hosts]).collect()
}

fn image(status: &PreviewImageStatus) -> String {
    let state = match (status.present, &status.digest, status.bytes) {
        (true, Some(digest), Some(bytes)) => copy::preview_image_downloaded(
            digest.chars().take(SHORT_DIGEST_CHARS).collect::<String>(),
            bytes.div_ceil(BYTES_PER_MEGABYTE),
        ),
        _ => copy::PREVIEW_IMAGE_NOT_DOWNLOADED.to_owned(),
    };
    copy::preview_service_image_line(&status.image, status.services.join(LIST_SEPARATOR), state)
}

fn source(source: PreviewRecipeSource) -> &'static str {
    match source {
        PreviewRecipeSource::ProjectFiles => copy::PREVIEW_RECIPE_PROJECT_FILES.as_str(),
        PreviewRecipeSource::Compose => copy::PREVIEW_RECIPE_COMPOSE.as_str(),
        PreviewRecipeSource::DevContainer => DEVCONTAINER_FILE,
        PreviewRecipeSource::Flake => FLAKE_FILE,
    }
}

fn list(values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| values.join(LIST_SEPARATOR))
}

fn service(service: &PreviewRecipeService, planned: bool) -> String {
    let ports = service.ports.iter().map(u16::to_string).collect::<Vec<_>>();
    let refusals = service.refusals.iter().map(refusal).collect::<Vec<_>>();
    let details = [
        service.frontend.then(|| copy::PREVIEW_SERVICE_FRONTEND.to_owned()),
        service.image.as_ref().map(copy::preview_service_image),
        service.build.as_ref().map(copy::preview_service_build),
        list(&ports).map(copy::preview_service_ports),
        list(&service.depends_on).map(copy::preview_service_needs),
        list(&service.environment).map(copy::preview_service_variables),
        list(&service.volumes).map(copy::preview_service_volumes),
        service.healthcheck.then(|| copy::PREVIEW_SERVICE_HEALTH_CHECK.to_owned()),
        (planned && !service.frontend).then(|| match list(&refusals) {
            None => copy::PREVIEW_SERVICE_CAN_START.to_owned(),
            Some(reasons) => copy::preview_service_cannot_start(reasons),
        }),
    ];
    let details = details.into_iter().flatten().collect::<Vec<_>>().join(DETAIL_SEPARATOR);
    copy::preview_recipe_service(&service.name, details)
}

pub fn refusal(refusal: &PreviewServiceRefusal) -> String {
    match refusal {
        PreviewServiceRefusal::Privileged => copy::PREVIEW_REFUSAL_PRIVILEGED,
        PreviewServiceRefusal::HostNamespace => copy::PREVIEW_REFUSAL_HOST_NAMESPACE,
        PreviewServiceRefusal::Devices => copy::PREVIEW_REFUSAL_DEVICES,
        PreviewServiceRefusal::ContainerSocket => copy::PREVIEW_REFUSAL_CONTAINER_SOCKET,
        PreviewServiceRefusal::OutsideRepository => copy::PREVIEW_REFUSAL_OUTSIDE,
        PreviewServiceRefusal::Platform => copy::PREVIEW_REFUSAL_PLATFORM,
        PreviewServiceRefusal::Swarm => copy::PREVIEW_REFUSAL_SWARM,
        PreviewServiceRefusal::Extends => copy::PREVIEW_REFUSAL_EXTENDS,
        PreviewServiceRefusal::Include => copy::PREVIEW_REFUSAL_INCLUDE,
        PreviewServiceRefusal::External => copy::PREVIEW_REFUSAL_EXTERNAL,
        PreviewServiceRefusal::RemoteBuild => copy::PREVIEW_REFUSAL_REMOTE_BUILD,
        PreviewServiceRefusal::BuildSecret => copy::PREVIEW_REFUSAL_BUILD_SECRET,
        PreviewServiceRefusal::NoImage => copy::PREVIEW_REFUSAL_NO_IMAGE,
        PreviewServiceRefusal::Profile => copy::PREVIEW_REFUSAL_PROFILE,
        PreviewServiceRefusal::MissingEnvironmentFile => copy::PREVIEW_REFUSAL_ENVIRONMENT_FILE,
        PreviewServiceRefusal::DependencyUnavailable => copy::PREVIEW_REFUSAL_DEPENDENCY,
        PreviewServiceRefusal::DependencyCycle => copy::PREVIEW_REFUSAL_CIRCLE,
        PreviewServiceRefusal::OverLimit => copy::PREVIEW_REFUSAL_LIMITS,
        PreviewServiceRefusal::Unreadable => copy::PREVIEW_REFUSAL_UNREADABLE,
        PreviewServiceRefusal::MissingDockerfile(path) => {
            return copy::preview_refusal_dockerfile(path);
        }
        PreviewServiceRefusal::UnresolvedBaseImage(image) => {
            return copy::preview_refusal_base_image(image);
        }
        PreviewServiceRefusal::MissingVariable(name) => {
            return copy::preview_refusal_variable(name);
        }
        PreviewServiceRefusal::UnsupportedSetting(name) => {
            return copy::preview_refusal_setting(name);
        }
    }
    .to_owned()
}
