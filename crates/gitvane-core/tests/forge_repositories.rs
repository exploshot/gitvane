use gitvane_core::forge_repositories::{ForgeRepositorySource, list_forge_repositories};
use gitvane_core::provider_commands::ProviderFuture;
use providers::contract::dto::{
    ForgeRepositoryListing, ForgeRepositorySummary, RepositoryPermissions, RepositorySummary,
};
use providers::contract::identity::RemoteRepositoryId;
use shared_types::forge_repository::{ForgeRepositoryQuery, ForgeVisibility};

const CLONED_PATH: &str = "owner/cloned";
const FRESH_PATH: &str = "owner/fresh";
const REMOTE_URL: &str = "git@github.com:Owner/Cloned.git";
const FIRST_PAGE: u32 = 1;

struct FixedSource(ForgeRepositoryListing);

impl ForgeRepositorySource for FixedSource {
    fn list_forge_repositories<'a>(
        &'a self,
        _connection_id: &'a str,
        _query: &'a ForgeRepositoryQuery,
    ) -> ProviderFuture<'a, ForgeRepositoryListing> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

fn summary(full_path: &str, id: u64) -> ForgeRepositorySummary {
    ForgeRepositorySummary {
        summary: RepositorySummary {
            remote_id: RemoteRepositoryId::from_number(id),
            full_path: full_path.to_owned(),
            default_branch: None,
            is_fork: false,
            upstream: None,
            upstream_full_path: None,
            permissions: RepositoryPermissions {
                read: true,
                write: false,
                review: false,
                administer: false,
            },
            web_url: format!("https://github.com/{full_path}"),
        },
        visibility: ForgeVisibility::Public,
        stars: 7,
        pushed_at: None,
    }
}

#[tokio::test]
async fn listing_marks_only_repositories_with_a_matching_local_remote_as_cloned() {
    let local = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(local.path()).unwrap();
    repository.remote("origin", REMOTE_URL).unwrap();
    let source = FixedSource(ForgeRepositoryListing {
        items: vec![summary(CLONED_PATH, 1), summary(FRESH_PATH, 2)],
        has_more: true,
    });
    let query = ForgeRepositoryQuery::new(None, None, FIRST_PAGE).unwrap();
    let locals = vec![local.path().to_string_lossy().into_owned()];
    let page = list_forge_repositories(&source, "conn", query, locals).await.unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.has_more);
    assert_eq!(page.page, FIRST_PAGE);
    assert_eq!(page.items[0].name, "cloned");
    assert_eq!(page.items[0].clone_url, "https://github.com/owner/cloned.git");
    assert_eq!(page.items[0].cloned_at.as_deref(), Some(&*local.path().to_string_lossy()));
    assert_eq!(page.items[1].cloned_at, None);
}
