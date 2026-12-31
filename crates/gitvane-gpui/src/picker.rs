use std::fmt::Display;
use std::future::Future;
use std::path::PathBuf;
use texts::Caption;

use gpui::{AsyncApp, Entity, PathPromptOptions};

use crate::copy;
use crate::messages::{MessageCentre, deliver_from_task};

pub fn directory_options(prompt: impl Into<Caption>) -> PathPromptOptions {
    let prompt: Caption = prompt.into();
    PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(prompt.into()),
    }
}

pub fn file_options(prompt: impl Into<Caption>, multiple: bool) -> PathPromptOptions {
    let prompt: Caption = prompt.into();
    PathPromptOptions { files: true, directories: false, multiple, prompt: Some(prompt.into()) }
}

async fn settled<Value, Inner: Display, Outer: Display>(
    picked: impl Future<Output = Result<Result<Value, Inner>, Outer>>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) -> Option<Value> {
    let failure = match picked.await {
        Ok(Ok(value)) => return Some(value),
        Ok(Err(error)) => error.to_string(),
        Err(error) => error.to_string(),
    };
    deliver_from_task(messages, copy::PICKER_FAILED, Some(failure), cx);
    None
}

pub async fn picked_paths<Inner: Display, Outer: Display>(
    picked: impl Future<Output = Result<Result<Option<Vec<PathBuf>>, Inner>, Outer>>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) -> Vec<PathBuf> {
    settled(picked, messages, cx).await.into_iter().flatten().flatten().collect()
}

pub async fn picked_save_path<Inner: Display, Outer: Display>(
    picked: impl Future<Output = Result<Result<Option<PathBuf>, Inner>, Outer>>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) -> Option<PathBuf> {
    settled(picked, messages, cx).await.flatten()
}
