use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use git_engine::RevisionBlobSource;
use serde::Serialize;
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::preview::{
    MAX_PREVIEW_CONFIG_BYTES, PreviewConfigurationOutcome, PreviewConfigurationSource,
    PreviewIdentity, PreviewRejection,
};
use shared_types::preview_services::{
    MAX_PREVIEW_PLAN_VALUE_BYTES, PreviewPlanValue, PreviewServiceRefusal,
};
use store::StoredPreviewSetup;

use crate::preview::PreviewService;
use crate::preview_image_source::{
    build_lines, chosen_builds, image_repository, preferred_compose, project_files,
    without_registry,
};
use crate::preview_recipe::{compose_document, join, parent, read};
use crate::preview_services::{ServiceInputs, assignments, service_plan};
use crate::preview_start_script::{chosen_script, start_scripts};
use crate::random_hex::random_hex;

const CREATED_SUFFIXES: [&str; 5] = ["_PASSWORD", "_PASS", "_SECRET", "_SECRET_KEY", "_SALT"];
const ASKED_WORDS: [&str; 6] =
    ["CLIENT_SECRET", "API_KEY", "PRIVATE", "PUBLIC", "SIGNING", "ENCRYPTION"];
const SECRET_WORDS: [&str; 5] = ["SECRET", "TOKEN", "PASSWORD", "PASSWD", "CREDENTIAL"];
const SECRET_SUFFIX: &str = "_KEY";
const CREATED_VALUE_BYTES: usize = 32;
const UNKNOWN_COMPOSE: &str = "the pull request has no such compose file";
const UNKNOWN_SCRIPT: &str = "the pull request has no such start script";
const UNKNOWN_DOCKERFILE: &str = "the pull request has no such Dockerfile or image";
const UNREADABLE_VALUES_FILE: &str = "the file with values cannot be read";
const UNREADABLE_VALUES: &str = "the kept preview values cannot be read";
const NO_RANDOMNESS: &str = "no random value could be created";

pub trait PreviewValueStore: Send + Sync {
    fn read(&self, repository_identity: &str) -> Result<Option<Vec<u8>>>;
    fn write(&self, repository_identity: &str, values: &[u8]) -> Result<()>;
    fn remove(&self, repository_identity: &str) -> Result<()>;
}

pub(crate) struct UnavailableValueStore;

impl PreviewValueStore for UnavailableValueStore {
    fn read(&self, _repository_identity: &str) -> Result<Option<Vec<u8>>> {
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::ServiceMissing,
        })
    }

    fn write(&self, repository_identity: &str, _values: &[u8]) -> Result<()> {
        self.read(repository_identity).map(|_| ())
    }

    fn remove(&self, repository_identity: &str) -> Result<()> {
        self.read(repository_identity).map(|_| ())
    }
}

#[derive(Debug, Clone, Default)]
pub struct PreviewSetupChoices {
    pub compose_file: Option<String>,
    pub dockerfiles: BTreeMap<String, String>,
    pub start_script: Option<String>,
    pub held: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewValueState {
    Missing,
    Created,
    Taken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSetupValue {
    pub name: String,
    pub state: PreviewValueState,
    pub creatable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSetupImage {
    pub image: String,
    pub dockerfile: Option<String>,
    pub found_in: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSetup {
    pub compose_file: Option<String>,
    pub compose_files: Vec<String>,
    pub dockerfiles: Vec<String>,
    pub start_script: Option<String>,
    pub start_scripts: Vec<String>,
    pub images: Vec<PreviewSetupImage>,
    pub values: Vec<PreviewSetupValue>,
    pub released: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PreviewSetupChange {
    pub compose_file: Option<String>,
    pub dockerfiles: Vec<(String, String)>,
    pub start_script: Option<String>,
    pub create_values: bool,
    pub values_file: Option<PathBuf>,
    pub typed_values: Vec<(String, PreviewPlanValue)>,
    pub release: bool,
}

fn asked_value(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ASKED_WORDS.iter().any(|word| name.contains(word))
}

fn password_value(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    CREATED_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

pub fn creatable_value(name: &str) -> bool {
    !asked_value(name) && password_value(name)
}

pub fn secret_value(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    asked_value(name)
        || password_value(name)
        || upper.ends_with(SECRET_SUFFIX)
        || SECRET_WORDS.iter().any(|word| upper.contains(word))
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

struct Named {
    view: PreviewSetup,
    missing: BTreeSet<String>,
}

fn named(repository_path: &str, revision: &str, stored: &StoredPreviewSetup) -> Result<Named> {
    let rejected = |reason: PreviewRejection| refused(&reason.to_string());
    let source = RevisionBlobSource::open(repository_path)?;
    let reader = source.revision(revision)?;
    let files = project_files(&reader).map_err(rejected)?;
    let lines = build_lines(&reader, &files).map_err(rejected)?;
    let builds = chosen_builds(&lines, &stored.dockerfiles);
    let mut names: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for path in &files.compose {
        let (directory, name) = match path.rsplit_once('/') {
            Some(split) => split,
            None => (".", path.as_str()),
        };
        names.entry(directory).or_default().insert(name.to_owned());
    }
    let preferred = names
        .iter()
        .filter_map(|(directory, names)| {
            let name = preferred_compose(names)?;
            Some(join(directory, name))
        })
        .min_by_key(|path| (path.matches('/').count(), path.clone()));
    let chosen = stored.compose_file.clone().filter(|path| files.compose.contains(path));
    let compose_file = chosen.or(preferred);
    let mut view = PreviewSetup {
        compose_file: compose_file.clone(),
        compose_files: files.compose.clone(),
        dockerfiles: files.dockerfiles.clone(),
        ..PreviewSetup::default()
    };
    let mut missing = BTreeSet::new();
    let Some(path) = compose_file else { return Ok(Named { view, missing }) };
    let Some(text) = read(&reader, &path).map_err(rejected)? else {
        return Ok(Named { view, missing });
    };
    let services = compose_document(&text)
        .and_then(|document| document.get("services").and_then(|found| found.as_object().cloned()));
    let images: BTreeSet<String> = services
        .iter()
        .flat_map(|services| services.values())
        .filter(|service| service.get("build").is_none())
        .filter_map(|service| service.get("image")?.as_str())
        .map(|image| image_repository(image).to_owned())
        .filter(|image| without_registry(image))
        .collect();
    view.images = images
        .into_iter()
        .map(|image| {
            let build = builds.get(&image);
            PreviewSetupImage {
                dockerfile: build.map(|build| build.dockerfile.clone()),
                found_in: build.and_then(|build| build.source.clone()),
                image,
            }
        })
        .collect();
    let scripts = start_scripts(&reader, &path).map_err(rejected)?;
    view.start_scripts = scripts.iter().map(|script| script.path.clone()).collect();
    view.start_script =
        chosen_script(scripts, stored.start_script.as_deref()).map(|script| script.path);
    let inputs = ServiceInputs { builds, ..ServiceInputs::default() };
    let scripted = view.start_script.is_some();
    let planned = service_plan(&reader, parent(&path), &text, (&inputs, scripted));
    if let Some(planned) = planned.map_err(rejected)? {
        missing = planned
            .plan
            .refused
            .into_iter()
            .flat_map(|(_, refusals)| refusals)
            .filter_map(|refusal| match refusal {
                PreviewServiceRefusal::MissingVariable(name) => Some(name),
                _ => None,
            })
            .collect();
    }
    Ok(Named { view, missing })
}

fn usable_value(wanted: &BTreeSet<String>, name: &str, value: &str) -> bool {
    wanted.contains(name) && !value.is_empty() && value.len() <= MAX_PREVIEW_PLAN_VALUE_BYTES
}

fn values_from_file(path: &Path, wanted: &BTreeSet<String>) -> Result<Vec<(String, String)>> {
    let held = std::fs::metadata(path).map_err(|_| refused(UNREADABLE_VALUES_FILE))?;
    if !held.is_file() || held.len() > MAX_PREVIEW_CONFIG_BYTES as u64 {
        return Err(refused(UNREADABLE_VALUES_FILE));
    }
    let text = std::fs::read_to_string(path).map_err(|_| refused(UNREADABLE_VALUES_FILE))?;
    Ok(assignments(&text).filter(|(name, value)| usable_value(wanted, name, value)).collect())
}

impl PreviewService {
    fn stored_setup(&self, identity: &PreviewIdentity) -> Result<StoredPreviewSetup> {
        Ok(match self.store().preview_setup(&identity.repository_identity)? {
            Some(setup) => setup,
            None => StoredPreviewSetup {
                repository_identity: identity.repository_identity.clone(),
                ..StoredPreviewSetup::default()
            },
        })
    }

    pub(crate) fn setup_choices(&self, identity: &PreviewIdentity) -> Result<PreviewSetupChoices> {
        let stored = self.stored_setup(identity)?;
        let released = stored.released_to.get(&identity.pull_request_id);
        let held = released.into_iter().flatten().cloned().collect();
        Ok(PreviewSetupChoices {
            compose_file: stored.compose_file,
            dockerfiles: stored.dockerfiles,
            start_script: stored.start_script,
            held,
        })
    }

    fn kept_values(&self, repository_identity: &str) -> Result<BTreeMap<String, String>> {
        match self.values.read(repository_identity)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| refused(UNREADABLE_VALUES)),
            None => Ok(BTreeMap::new()),
        }
    }

    pub(crate) fn released_values(
        &self,
        identity: &PreviewIdentity,
    ) -> Result<BTreeMap<String, String>> {
        let held = self.setup_choices(identity)?.held;
        if held.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut values = self.kept_values(&identity.repository_identity)?;
        values.retain(|name, _| held.contains(name));
        Ok(values)
    }

    async fn named_setup(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
        stored: StoredPreviewSetup,
    ) -> Result<(PreviewSetup, BTreeSet<String>)> {
        let path = repository_path.to_owned();
        let revision = identity.revision.clone();
        let held = stored.clone();
        let (mut view, missing) = self
            .scheduled_repository(repository_path, move || {
                let found = named(&path, &revision, &held)?;
                Ok((found.view, found.missing))
            })
            .await?;
        view.released = stored.released_to.get(&identity.pull_request_id).is_some_and(|names| {
            missing.iter().all(|name| names.contains(name) || !stored.holds(name))
        });
        view.values = missing
            .iter()
            .map(|name| PreviewSetupValue {
                state: match (
                    stored.created_values.contains(name),
                    stored.taken_values.contains(name),
                ) {
                    (_, true) => PreviewValueState::Taken,
                    (true, false) => PreviewValueState::Created,
                    (false, false) => PreviewValueState::Missing,
                },
                creatable: creatable_value(name),
                name: name.clone(),
            })
            .collect();
        Ok((view, missing))
    }

    pub async fn setup(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
    ) -> Result<PreviewSetup> {
        let stored = self.stored_setup(identity)?;
        Ok(self.named_setup(repository_path, identity, stored).await?.0)
    }

    pub async fn save_setup(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
        change: PreviewSetupChange,
    ) -> Result<PreviewSetup> {
        let mut stored = self.stored_setup(identity)?;
        stored.repository_path = repository_path.to_owned();
        if let Some(compose_file) = change.compose_file {
            stored.compose_file = Some(compose_file);
        }
        stored.dockerfiles.extend(change.dockerfiles.iter().cloned());
        if let Some(start_script) = &change.start_script {
            stored.start_script = Some(start_script.clone());
        }
        let (view, missing) = self.named_setup(repository_path, identity, stored.clone()).await?;
        if stored.compose_file.as_ref().is_some_and(|file| !view.compose_files.contains(file)) {
            return Err(refused(UNKNOWN_COMPOSE));
        }
        let unknown = |script: &String| !script.is_empty() && !view.start_scripts.contains(script);
        if change.start_script.as_ref().is_some_and(unknown) {
            return Err(refused(UNKNOWN_SCRIPT));
        }
        let known = |(image, dockerfile): &(String, String)| {
            view.images.iter().any(|held| held.image == *image)
                && (dockerfile.is_empty() || view.dockerfiles.contains(dockerfile))
        };
        if !change.dockerfiles.iter().all(known) {
            return Err(refused(UNKNOWN_DOCKERFILE));
        }
        let mut taken = match &change.values_file {
            Some(path) => values_from_file(path, &missing)?,
            None => Vec::new(),
        };
        taken.extend(
            change
                .typed_values
                .iter()
                .filter(|(name, value)| usable_value(&missing, name, value.expose()))
                .map(|(name, value)| (name.clone(), value.expose().to_owned())),
        );
        let created: Vec<&String> = match change.create_values {
            true => {
                missing.iter().filter(|name| creatable_value(name) && !stored.holds(name)).collect()
            }
            false => Vec::new(),
        };
        if !taken.is_empty() || !created.is_empty() {
            let mut values = self.kept_values(&identity.repository_identity)?;
            for name in created {
                let value =
                    random_hex::<CREATED_VALUE_BYTES>().map_err(|_| refused(NO_RANDOMNESS))?;
                values.insert(name.clone(), value);
                stored.created_values.insert(name.clone());
            }
            for (name, value) in taken {
                stored.created_values.remove(&name);
                stored.taken_values.insert(name.clone());
                values.insert(name, value);
            }
            let bytes = serde_json::to_vec(&values).map_err(|_| refused(UNREADABLE_VALUES))?;
            self.values.write(&identity.repository_identity, &bytes)?;
        }
        let supplied = change.values_file.is_some() || !change.typed_values.is_empty();
        if change.release || change.create_values || supplied {
            let shown: Vec<_> = missing.iter().filter(|name| stored.holds(name)).cloned().collect();
            stored.released_to.entry(identity.pull_request_id.clone()).or_default().extend(shown);
        }
        for dropped in self.store().keep_preview_setup(&stored)? {
            if dropped.holds_values() {
                self.values.remove(&dropped.repository_identity)?;
            }
        }
        self.propose_again(repository_path, identity).await?;
        self.setup(repository_path, identity).await
    }

    async fn propose_again(&self, repository_path: &str, identity: &PreviewIdentity) -> Result<()> {
        let prior = self.settings(identity.clone())?.map(|held| held.proposal_sha256);
        if let PreviewConfigurationOutcome::Draft(draft) =
            self.read_configuration(repository_path, identity, false).await?
            && draft.source == PreviewConfigurationSource::Detected
        {
            self.save_proposals(identity.clone(), draft.layers, draft.context, prior)?;
        }
        Ok(())
    }
}
