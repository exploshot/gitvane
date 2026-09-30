use reqwest::Url;
use serde_json::Value;
use shared_errors::Result;
use shared_types::provider::ProviderIssue;

use crate::contract::identity::ProviderInstance;
use crate::wire;

pub fn github_issue(value: &Value, instance: &ProviderInstance) -> Result<Option<ProviderIssue>> {
    if value.get("pull_request").is_some() {
        return Ok(None);
    }
    issue(value, instance, "number", "user", "login", "html_url").map(Some)
}

pub fn gitlab_issue(value: &Value, instance: &ProviderInstance) -> Result<ProviderIssue> {
    issue(value, instance, "iid", "author", "username", "web_url")
}

fn issue(
    value: &Value,
    instance: &ProviderInstance,
    number_field: &str,
    author_field: &str,
    login_field: &str,
    url_field: &str,
) -> Result<ProviderIssue> {
    let number = wire::count(value, number_field)?;
    if number == 0 {
        return Err(wire::rejected(number_field));
    }
    let raw_url = wire::text(value, url_field)?;
    let url = Url::parse(&raw_url).map_err(|_| wire::rejected(url_field))?;
    let web_url = instance.web_origin().accept(&url)?.to_string();
    Ok(ProviderIssue {
        number,
        title: wire::text(value, "title")?,
        author: wire::text(wire::object(value, author_field)?, login_field)?,
        web_url,
    })
}
