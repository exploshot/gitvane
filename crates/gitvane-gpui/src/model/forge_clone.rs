use std::collections::BTreeSet;

use shared_errors::{CredentialStoreUnavailableReason, Result};
use shared_types::forge_repository::{
    FIRST_FORGE_PAGE, ForgeRepository, ForgeRepositoryPage, ForgeRepositoryQuery,
};
use shared_types::provider::ProviderAccount;
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneUrl, RemoteCloneRequest,
};

use super::source_dialog::clone_destination;

const OWNER_SEPARATOR: char = '/';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeAction {
    SelectAccount(usize),
    Search(String),
    SelectOwner(Option<String>),
    LoadMore,
    Retry,
    Toggle(usize),
    CloneRow(usize),
    Connect,
    StartClone,
    OpenFolder,
    Browse,
    Next,
    Back,
    Skip,
    Close,
    CloneSelected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstRun {
    AwaitingAccounts,
    AwaitingRecents,
    Done,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum WizardStep {
        Welcome => (None, None),
        Choose => (Some(Self::Destination), Some(Self::Welcome)),
        Destination => (None, Some(Self::Choose)),
    }
    next: Option<Self> = 0;
    previous: Option<Self> = 1;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ForgeListing {
    #[default]
    Loading,
    Loaded,
    Failed,
}

#[derive(Debug, Default)]
pub struct ForgeBrowser {
    blocked: Option<CredentialStoreUnavailableReason>,
    accounts: Vec<ProviderAccount>,
    account: usize,
    search: String,
    owner: Option<String>,
    owners: BTreeSet<String>,
    rows: Vec<ForgeRepository>,
    has_more: bool,
    next_page: u32,
    generation: u64,
    listing: ForgeListing,
    selected: BTreeSet<String>,
}

impl ForgeBrowser {
    pub fn accounts(&self) -> &[ProviderAccount] {
        &self.accounts
    }

    pub fn without_accounts(&self) -> bool {
        self.listing == ForgeListing::Loaded && self.accounts.is_empty()
    }

    pub fn account(&self) -> usize {
        self.account
    }

    pub fn search(&self) -> &str {
        &self.search
    }

    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub fn owners(&self) -> Vec<String> {
        self.owners.iter().cloned().collect()
    }

    pub fn rows(&self) -> &[ForgeRepository] {
        &self.rows
    }

    pub fn has_more(&self) -> bool {
        self.has_more
    }

    pub fn listing(&self) -> ForgeListing {
        self.listing
    }

    pub fn is_selected(&self, index: usize) -> bool {
        self.rows.get(index).is_some_and(|row| self.selected.contains(&row.clone_url))
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    pub fn connection_id(&self) -> Option<String> {
        self.accounts.get(self.account).map(|account| account.connection_id.clone())
    }

    pub fn set_accounts(&mut self, accounts: Vec<ProviderAccount>, unreadable: bool) {
        let kept = self.connection_id().and_then(|connection| {
            accounts.iter().position(|account| account.connection_id == connection)
        });
        self.accounts = accounts;
        match kept {
            Some(index) => self.account = index,
            None => {
                self.account = 0;
                self.clear_owners();
            }
        }
        self.reset_results();
        if self.accounts.is_empty() {
            self.listing = if unreadable { ForgeListing::Failed } else { ForgeListing::Loaded };
        }
    }

    pub fn blocked(&self) -> Option<CredentialStoreUnavailableReason> {
        self.blocked
    }

    pub fn block(&mut self, reason: Option<CredentialStoreUnavailableReason>) {
        self.blocked = reason;
    }

    pub fn begin_accounts(&mut self) {
        self.blocked = None;
        if self.accounts.is_empty() {
            self.listing = ForgeListing::Loading;
        }
    }

    pub fn fail_accounts(&mut self) {
        if self.accounts.is_empty() {
            self.listing = ForgeListing::Failed;
        }
    }

    pub fn select_account(&mut self, index: usize) {
        if index < self.accounts.len() {
            self.account = index;
            self.clear_owners();
            self.reset_results();
        }
    }

    pub fn set_search(&mut self, search: String) {
        self.search = search;
    }

    pub fn select_owner(&mut self, owner: Option<String>) {
        self.owner = owner;
    }

    pub fn begin_query(&mut self, more: bool) -> Result<Option<(u64, ForgeRepositoryQuery)>> {
        if self.connection_id().is_none() {
            return Ok(None);
        }
        self.blocked = None;
        if more && self.listing == ForgeListing::Loading {
            return Ok(None);
        }
        let page = if more { self.next_page } else { FIRST_FORGE_PAGE };
        let search = Some(self.search.trim().to_owned()).filter(|search| !search.is_empty());
        if !more {
            self.clear_rows();
        }
        let query = match ForgeRepositoryQuery::new(search, self.owner.clone(), page) {
            Ok(query) => query,
            Err(error) => {
                self.generation += 1;
                self.fail(self.generation);
                return Err(error);
            }
        };
        if !more {
            self.generation += 1;
        }
        self.listing = ForgeListing::Loading;
        Ok(Some((self.generation, query)))
    }

    pub fn fail(&mut self, generation: u64) {
        if generation == self.generation {
            self.listing = ForgeListing::Failed;
        }
    }

    pub fn apply(&mut self, generation: u64, page: ForgeRepositoryPage) {
        if generation != self.generation {
            return;
        }
        self.listing = ForgeListing::Loaded;
        self.owners.extend(
            page.items
                .iter()
                .filter_map(|row| row.full_path.rsplit_once(OWNER_SEPARATOR))
                .map(|(owner, _)| owner.to_owned()),
        );
        for row in page.items {
            if self.rows.iter().all(|listed| listed.clone_url != row.clone_url) {
                self.rows.push(row);
            }
        }
        self.has_more = page.has_more;
        self.next_page = page.page + 1;
    }

    pub fn toggle(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index)
            && !self.selected.remove(&row.clone_url)
        {
            self.selected.insert(row.clone_url.clone());
        }
    }

    pub fn request(&self, index: usize, folder: &str) -> Option<Result<RemoteCloneRequest>> {
        self.rows.get(index).map(|row| clone_request(row, folder))
    }

    pub fn selected_requests(&self, folder: &str) -> Result<Vec<RemoteCloneRequest>> {
        self.rows
            .iter()
            .filter(|row| self.selected.contains(&row.clone_url))
            .map(|row| clone_request(row, folder))
            .collect()
    }

    fn clear_owners(&mut self) {
        self.owner = None;
        self.owners.clear();
    }

    fn clear_rows(&mut self) {
        self.rows.clear();
        self.selected.clear();
        self.has_more = false;
    }

    fn reset_results(&mut self) {
        self.clear_rows();
        self.listing = ForgeListing::Loading;
        self.generation += 1;
    }
}

fn clone_request(row: &ForgeRepository, folder: &str) -> Result<RemoteCloneRequest> {
    RemoteCloneRequest::new(
        CloneUrl::try_from(row.clone_url.clone())?,
        clone_destination(folder, &row.name)?,
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
}
