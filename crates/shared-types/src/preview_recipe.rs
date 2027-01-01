use serde::{Deserialize, Serialize};

use crate::preview::{MAX_PREVIEW_PATH_BYTES, PREVIEW_SHA256_HEX_BYTES, validate_preview_path};
use crate::preview_services::PreviewServiceRefusal;

pub const MAX_PREVIEW_RECIPE_BYTES: usize = 16 * 1024;
pub const MAX_PREVIEW_RECIPE_FILES: usize = 16;
const MAX_PREVIEW_UNREADABLE_FILES: usize = 2 * MAX_PREVIEW_RECIPE_FILES;
pub const MAX_PREVIEW_SERVICES: usize = 32;
pub const MAX_PREVIEW_SERVICE_VALUES: usize = 64;
pub const MAX_PREVIEW_NAME_BYTES: usize = 128;
pub const MAX_PREVIEW_REFERENCE_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewRecipeSource {
    ProjectFiles,
    Compose,
    DevContainer,
    Flake,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRecipeFile {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRecipeService {
    pub name: String,
    pub frontend: bool,
    pub image: Option<String>,
    pub build: Option<String>,
    pub ports: Vec<u16>,
    pub environment: Vec<String>,
    pub depends_on: Vec<String>,
    pub healthcheck: bool,
    pub volumes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<PreviewServiceRefusal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRecipe {
    pub source: PreviewRecipeSource,
    pub files: Vec<PreviewRecipeFile>,
    pub services: Vec<PreviewRecipeService>,
    pub entries: Vec<String>,
    pub unreadable: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_script: Option<String>,
}

pub fn preview_recipe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PREVIEW_NAME_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

pub fn preview_recipe_reference(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PREVIEW_REFERENCE_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-/:@${}".contains(&byte))
}

impl PreviewRecipeService {
    fn valid(&self) -> bool {
        preview_recipe_name(&self.name)
            && [&self.image, &self.build]
                .into_iter()
                .flatten()
                .all(|value| preview_recipe_reference(value))
            && self.ports.len() <= MAX_PREVIEW_SERVICE_VALUES
            && [&self.environment, &self.depends_on].into_iter().all(|names| {
                names.len() <= MAX_PREVIEW_SERVICE_VALUES
                    && names.iter().all(|name| preview_recipe_name(name))
            })
            && self.volumes.len() <= MAX_PREVIEW_SERVICE_VALUES
            && self.volumes.iter().all(|volume| preview_recipe_reference(volume))
            && self.refusals.len() <= MAX_PREVIEW_SERVICE_VALUES
            && self.refusals.iter().all(|refusal| match refusal {
                PreviewServiceRefusal::MissingVariable(name)
                | PreviewServiceRefusal::UnsupportedSetting(name) => preview_recipe_name(name),
                _ => true,
            })
    }
}

impl PreviewRecipe {
    pub fn is_valid(&self) -> bool {
        let path = |path: &str| {
            path.len() <= MAX_PREVIEW_PATH_BYTES && validate_preview_path(path).is_ok()
        };
        self.files.len() <= MAX_PREVIEW_RECIPE_FILES + MAX_PREVIEW_SERVICES
            && self.files.iter().all(|file| {
                path(&file.path)
                    && file.sha256.len() == PREVIEW_SHA256_HEX_BYTES
                    && file.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            && self.services.len() <= MAX_PREVIEW_SERVICES
            && self.services.iter().all(PreviewRecipeService::valid)
            && self.entries.len() <= MAX_PREVIEW_SERVICE_VALUES
            && self.entries.iter().all(|entry| preview_recipe_name(entry))
            && self.unreadable.len() <= MAX_PREVIEW_UNREADABLE_FILES
            && self.unreadable.iter().all(|file| path(file))
            && self.start_script.iter().all(|script| path(script))
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_PREVIEW_RECIPE_BYTES)
    }
}
