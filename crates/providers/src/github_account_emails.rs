use serde_json::Value;
use shared_errors::Result;

use crate::github::GithubAdapter;
use crate::transport::{
    GuardedPage,
    pagination::{DEFAULT_PAGE_SIZE, PageCursor},
};
use crate::wire;

const USER_SEGMENT: &str = "user";
const EMAILS_SEGMENT: &str = "emails";
const PER_PAGE_PARAMETER: &str = "per_page";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEmails {
    pub login: String,
    pub emails: Vec<String>,
}

impl GithubAdapter {
    pub async fn account_emails(&self) -> Result<AccountEmails> {
        let user = self.client().get(&[USER_SEGMENT]).await?;
        let mut emails = Vec::new();
        if let Some(public) = wire::optional_text(&user, "email")? {
            emails.push(public);
        }
        let query = [(PER_PAGE_PARAMETER, DEFAULT_PAGE_SIZE.to_string())];
        let page = self
            .client()
            .guarded_page(&[USER_SEGMENT, EMAILS_SEGMENT], &query, PageCursor::First)
            .await?;
        if let GuardedPage::Available(page) = page {
            for entry in &page.items {
                if verified_email(entry)? {
                    emails.push(wire::text(entry, "email")?);
                }
            }
        }
        Ok(AccountEmails { login: wire::text(&user, "login")?, emails })
    }
}

fn verified_email(entry: &Value) -> Result<bool> {
    wire::flag(entry, "verified")
}
