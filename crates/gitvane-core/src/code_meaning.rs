use std::sync::Arc;

use providers::ai_help_client::{embed, list_models};
use providers::model_keys::ModelSecret;
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::CodeMeaningChoice;
use shared_types::ai_help::{AiHelpServiceIdentity, AiHelpSettings};
use store::{EmbeddingModel, SqlStore};
use tokio::sync::watch;
use workspace_runtime::code_index::CodeMeaning;

use crate::ai_help::{Connection, blocking, connection, stored_key};

const DIMENSION_PROBE: &str = "fn main() {}";
const SERVICE_QUANTISATION: &str = "service";
const CHUNKER: u32 = 1;
const REQUEST_THREAD_FAILED: &str = "the embedding request thread failed";

fn active_choice(store: &SqlStore) -> Result<Option<CodeMeaningChoice>> {
    let service = store::get_ai_help_settings(store)?.service;
    Ok(store::get_code_meaning_choice(store)?.filter(|choice| choice.service == service))
}

fn chosen_connection(store: &SqlStore, choice: &CodeMeaningChoice) -> Result<Connection> {
    let settings = AiHelpSettings { service: choice.service.clone(), models: Default::default() };
    connection(store, &settings)
}

fn reach(
    store: &SqlStore,
    choice: &CodeMeaningChoice,
) -> Result<(AiHelpServiceIdentity, Option<ModelSecret>)> {
    let connection = chosen_connection(store, choice)?;
    let key = stored_key(connection.handle.as_deref())?;
    Ok((connection.service, key))
}

pub async fn code_meaning_choice(store: Arc<SqlStore>) -> Result<Option<CodeMeaningChoice>> {
    blocking(move || store::get_code_meaning_choice(&store)).await
}

pub async fn code_meaning_models(store: Arc<SqlStore>) -> Result<Vec<String>> {
    let (_, address, key) = blocking(move || chosen_service(&store)).await?;
    let (_keep, mut cancel) = watch::channel(false);
    list_models(&address, key.as_ref(), &mut cancel).await
}

pub async fn switch_code_meaning(
    store: Arc<SqlStore>,
    model: Option<String>,
) -> Result<Option<CodeMeaningChoice>> {
    let choice = match model {
        Some(model) => Some(probed(Arc::clone(&store), model).await?),
        None => None,
    };
    let saved = choice.clone();
    blocking(move || store::set_code_meaning_choice(&store, saved.as_ref())).await?;
    Ok(choice)
}

fn chosen_service(store: &SqlStore) -> Result<(CodeMeaningChoice, String, Option<ModelSecret>)> {
    let service = store::get_ai_help_settings(store)?.service;
    let choice = CodeMeaningChoice { service, model: String::new(), dimensions: 0 };
    let (identity, key) = reach(store, &choice)?;
    Ok((choice, identity.address, key))
}

async fn probed(store: Arc<SqlStore>, model: String) -> Result<CodeMeaningChoice> {
    let (mut choice, address, key) = blocking(move || chosen_service(&store)).await?;
    let (_keep, mut cancel) = watch::channel(false);
    choice.model = model;
    let probe = [DIMENSION_PROBE.to_owned()];
    let vectors = embed(&address, key.as_ref(), &choice.model, &probe, &mut cancel).await?;
    choice.dimensions = vectors
        .first()
        .and_then(|vector| u32::try_from(vector.len()).ok())
        .ok_or(Error::AiHelp { reason: AiHelpRefusal::FormatNotUnderstood })?;
    Ok(choice)
}

pub struct ChosenCodeMeaning {
    store: Arc<SqlStore>,
}

impl ChosenCodeMeaning {
    pub fn new(store: Arc<SqlStore>) -> Self {
        Self { store }
    }
}

impl CodeMeaning for ChosenCodeMeaning {
    fn model(&self) -> Result<Option<EmbeddingModel>> {
        let Some(choice) = active_choice(&self.store)? else { return Ok(None) };
        let identity = chosen_connection(&self.store, &choice)?.service;
        Ok(Some(EmbeddingModel {
            id: choice.model,
            revision: identity.address,
            dimensions: choice.dimensions,
            quantisation: SERVICE_QUANTISATION.to_owned(),
            chunker: CHUNKER,
        }))
    }

    fn vectors(&self, model: &EmbeddingModel, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let Some(choice) = active_choice(&self.store)? else {
            return Err(Error::AiHelp { reason: AiHelpRefusal::Off });
        };
        let (identity, key) = reach(&self.store, &choice)?;
        if choice.model != model.id || identity.address != model.revision {
            return Err(Error::CodeEmbeddingMismatch);
        }
        let failed = || Error::Ipc { detail: REQUEST_THREAD_FAILED.to_owned() };
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| failed())?;
                    let (_keep, mut cancel) = watch::channel(false);
                    runtime.block_on(embed(
                        &identity.address,
                        key.as_ref(),
                        &model.id,
                        texts,
                        &mut cancel,
                    ))
                })
                .join()
                .map_err(|_| failed())?
        })
    }
}
