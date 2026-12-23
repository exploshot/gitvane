use std::sync::Arc;

use clap::{Args, Subcommand};
use gitvane_core::forge_repositories::list_forge_repositories;
use shared_types::forge_repository::{
    FIRST_FORGE_PAGE, ForgeRepository, ForgeRepositoryPage, ForgeRepositoryQuery, ForgeVisibility,
};

use crate::commands::issue::provider_session;
use crate::data_dir;
use crate::reply::{Failure, Output};

const REPOS_COMMAND: &str = "forge.repos";
const FIELD_SEPARATOR: &str = "\t";
const LINE_SEPARATOR: &str = "\n";
const MISSING_FIELD: &str = "-";
const CLONED_MARKER: &str = "cloned at";
const PUBLIC_LABEL: &str = "public";
const PRIVATE_LABEL: &str = "private";
const INTERNAL_LABEL: &str = "internal";
const LOCAL_REPOSITORY_NOTICE: &str = "note: could not read local repository";
const MORE_PAGES_NOTICE: &str = "more repositories: pass --page";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ForgeCommand {
    #[command(about = "List the repositories a provider account can clone")]
    Repos(ReposArgs),
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ReposArgs {
    #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
    account: String,
    #[arg(long, value_parser = crate::parse_text, help = "Search repositories by name")]
    search: Option<String>,
    #[arg(long, value_parser = crate::parse_text, help = "Restrict to one user, organisation or group")]
    owner: Option<String>,
    #[arg(long, default_value_t = FIRST_FORGE_PAGE, help = "Result page, starting at 1")]
    page: u32,
    #[arg(long = "known-repo", value_parser = crate::parse_text, help = "Local repository to match as already cloned")]
    known_repositories: Vec<String>,
    #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
    token_env: Option<String>,
}

pub async fn run(command: ForgeCommand) -> Result<Output, Failure> {
    match command {
        ForgeCommand::Repos(args) => repos(args).await,
    }
}

async fn repos(args: ReposArgs) -> Result<Output, Failure> {
    let query = ForgeRepositoryQuery::new(args.search, args.owner, args.page)?;
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let session = provider_session(store, &args.account, args.token_env).await?;
    let page =
        list_forge_repositories(&session, &args.account, query, args.known_repositories).await?;
    let text = repositories_text(&page);
    Output::new(REPOS_COMMAND, &page, text)
}

fn repositories_text(page: &ForgeRepositoryPage) -> String {
    let mut lines: Vec<String> = page.items.iter().map(repository_line).collect();
    for failure in &page.unavailable_local_repositories {
        lines.push(format!(
            "{LOCAL_REPOSITORY_NOTICE} {:?}: {}",
            crate::views::sanitize(&failure.path),
            crate::views::sanitize(&failure.reason)
        ));
    }
    if page.has_more {
        lines.push(MORE_PAGES_NOTICE.to_owned());
    }
    lines.push(String::new());
    lines.join(LINE_SEPARATOR)
}

fn repository_line(repository: &ForgeRepository) -> String {
    let mut fields = vec![
        repository.full_path.clone(),
        visibility_label(repository.visibility).to_owned(),
        repository.stars.to_string(),
        repository.pushed_at.as_deref().map_or(MISSING_FIELD.to_owned(), str::to_owned),
    ];
    if let Some(path) = &repository.cloned_at {
        fields.push(format!("{CLONED_MARKER} {path}"));
    }
    fields.join(FIELD_SEPARATOR)
}

fn visibility_label(visibility: ForgeVisibility) -> &'static str {
    match visibility {
        ForgeVisibility::Public => PUBLIC_LABEL,
        ForgeVisibility::Private => PRIVATE_LABEL,
        ForgeVisibility::Internal => INTERNAL_LABEL,
    }
}
