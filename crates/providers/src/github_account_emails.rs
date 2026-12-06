use std::collections::HashMap;

use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::identity::RepositoryIdentity;
use crate::github::GithubAdapter;
use crate::transport::{
    GuardedPage,
    pagination::{DEFAULT_PAGE_SIZE, Page, PageCursor},
};
use crate::wire;

const USER_SEGMENT: &str = "user";
const EMAILS_SEGMENT: &str = "emails";
const REPOS_SEGMENT: &str = "repos";
const COMMITS_SEGMENT: &str = "commits";
const PER_PAGE_PARAMETER: &str = "per_page";
const COMMIT_FIELD: &str = "commit";
const AUTHOR_FIELD: &str = "author";
const COMMITTER_FIELD: &str = "committer";
const EMAIL_FIELD: &str = "email";
const LOGIN_FIELD: &str = "login";
const VERIFIED_FIELD: &str = "verified";
const ACCOUNT_EMAILS_UNAUTHORIZED: &str =
    "the provider credential is not authorized to list the account emails";
const ACCOUNT_EMAILS_UNAVAILABLE: &str = "the provider does not expose the account emails";
const COMMITS_UNAUTHORIZED: &str =
    "the provider credential is not authorized to list the repository commits";
const COMMITS_UNAVAILABLE: &str = "the provider does not expose the repository commits";

pub type EmailLogins = HashMap<String, String>;

#[derive(Debug, Default)]
pub struct EmailLoginsOutcome {
    pub logins: EmailLogins,
    pub failures: Vec<Error>,
}

impl GithubAdapter {
    pub async fn email_logins(&self, repository: &RepositoryIdentity) -> EmailLoginsOutcome {
        let mut outcome = EmailLoginsOutcome::default();
        for sourced in
            [self.commit_email_logins(repository).await, self.account_email_logins().await]
        {
            match sourced {
                Ok(logins) => outcome.logins.extend(logins),
                Err(failure) => outcome.failures.push(failure),
            }
        }
        outcome
    }

    async fn account_email_logins(&self) -> Result<EmailLogins> {
        let user = self.client().get(&[USER_SEGMENT]).await?;
        let login = wire::text(&user, LOGIN_FIELD)?;
        let mut emails = Vec::new();
        if let Some(public) = wire::optional_text(&user, EMAIL_FIELD)? {
            emails.push(public);
        }
        let query = [(PER_PAGE_PARAMETER, DEFAULT_PAGE_SIZE.to_string())];
        let page = self
            .client()
            .guarded_page(&[USER_SEGMENT, EMAILS_SEGMENT], &query, PageCursor::First)
            .await?;
        let page = available(page, ACCOUNT_EMAILS_UNAUTHORIZED, ACCOUNT_EMAILS_UNAVAILABLE)?;
        for entry in &page.items {
            if wire::flag(entry, VERIFIED_FIELD)? {
                emails.push(wire::text(entry, EMAIL_FIELD)?);
            }
        }
        Ok(emails.into_iter().map(|email| (email.to_ascii_lowercase(), login.clone())).collect())
    }

    async fn commit_email_logins(&self, repository: &RepositoryIdentity) -> Result<EmailLogins> {
        let (owner, name) = repository.locator().require_flat()?;
        let query = [(PER_PAGE_PARAMETER, DEFAULT_PAGE_SIZE.to_string())];
        let page = self
            .client()
            .guarded_page(&[REPOS_SEGMENT, owner, name, COMMITS_SEGMENT], &query, PageCursor::First)
            .await?;
        let page = available(page, COMMITS_UNAUTHORIZED, COMMITS_UNAVAILABLE)?;
        let mut logins = EmailLogins::new();
        for entry in &page.items {
            let commit = wire::object(entry, COMMIT_FIELD)?;
            for role in [AUTHOR_FIELD, COMMITTER_FIELD] {
                record_pair(&mut logins, entry, commit, role)?;
            }
        }
        Ok(logins)
    }
}

fn available(page: GuardedPage, unauthorized: &str, unavailable: &str) -> Result<Page<Value>> {
    match page {
        GuardedPage::Available(page) => Ok(page),
        GuardedPage::Unauthorized => Err(Error::Validation { reason: unauthorized.to_owned() }),
        GuardedPage::EndpointUnavailable => {
            Err(Error::Validation { reason: unavailable.to_owned() })
        }
    }
}

fn record_pair(logins: &mut EmailLogins, entry: &Value, commit: &Value, role: &str) -> Result<()> {
    let Some(account) = wire::optional_object(entry, role)? else {
        return Ok(());
    };
    let Some(signature) = wire::optional_object(commit, role)? else {
        return Ok(());
    };
    if let Some(email) = wire::optional_text(signature, EMAIL_FIELD)? {
        logins.insert(email.to_ascii_lowercase(), wire::text(account, LOGIN_FIELD)?);
    }
    Ok(())
}
