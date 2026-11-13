use std::fmt::Display;
use std::future::Future;
use std::path::PathBuf;

use gpui::{AsyncApp, Entity, PathPromptOptions};

use crate::copy;
use crate::messages::{MessageCentre, deliver_from_task};

pub fn directory_options(prompt: &'static str) -> PathPromptOptions {
    PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(prompt.into()),
    }
}

pub async fn picked_directories<Inner: Display, Outer: Display>(
    picked: impl Future<Output = Result<Result<Option<Vec<PathBuf>>, Inner>, Outer>>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) -> Vec<PathBuf> {
    let failure = match picked.await {
        Ok(Ok(paths)) => return paths.into_iter().flatten().collect(),
        Ok(Err(error)) => error.to_string(),
        Err(error) => error.to_string(),
    };
    deliver_from_task(messages, copy::PICKER_FAILED, Some(failure), cx);
    Vec::new()
}
