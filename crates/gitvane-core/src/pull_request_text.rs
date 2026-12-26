use shared_errors::Result;
use shared_types::provider::{
    ProviderPullRequestAction, ProviderPullRequestActionRequest, ProviderRepository,
};

use crate::provider_commands::{
    resolve_provider_review_read_target, run_provider_pull_request_action_impl,
};
use crate::provider_service::ProviderService;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestText {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextWrite {
    Saved,
    Unsure,
    Changed(PullRequestText),
}

async fn standing(
    provider: &ProviderService,
    repository: &ProviderRepository,
    number: u64,
) -> Result<(PullRequestText, String)> {
    provider.restore_once().await?;
    let (connection, identity) = resolve_provider_review_read_target(provider, repository).await?;
    let change = connection.request(&identity, number).await?;
    let text = PullRequestText { title: change.title, body: change.body.replace("\r\n", "\n") };
    Ok((text, change.head_oid))
}

pub async fn read_pull_request_text(
    provider: &ProviderService,
    repository: &ProviderRepository,
    number: u64,
) -> Result<PullRequestText> {
    Ok(standing(provider, repository, number).await?.0)
}

pub async fn write_pull_request_text(
    provider: &ProviderService,
    repository: ProviderRepository,
    number: u64,
    seen: &PullRequestText,
    new: PullRequestText,
) -> Result<TextWrite> {
    let (current, expected_head) = standing(provider, &repository, number).await?;
    if current != *seen && current != new {
        return Ok(TextWrite::Changed(current));
    }
    let action = ProviderPullRequestAction::SetText { title: new.title, body: new.body };
    let request = ProviderPullRequestActionRequest { repository, number, expected_head, action };
    let receipt = run_provider_pull_request_action_impl(provider, request).await?;
    Ok(if receipt.confirmed { TextWrite::Saved } else { TextWrite::Unsure })
}
