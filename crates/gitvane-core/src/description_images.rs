use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
pub use providers::github_blob::DescriptionImage;
use shared_errors::Error;

use crate::{provider_adapter::Adapter, provider_service::ProviderService};

const UNSUPPORTED_CONNECTION: &str = "Description images load only through a GitHub connection";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DescriptionImageScope {
    connection: String,
    remote_id: String,
    full_path: String,
    head_branch: Option<String>,
}

impl DescriptionImageScope {
    pub fn new(
        connection: &str,
        remote_id: &str,
        full_path: &str,
        head_branch: Option<&str>,
    ) -> Self {
        Self {
            connection: connection.to_owned(),
            remote_id: remote_id.to_owned(),
            full_path: full_path.to_owned(),
            head_branch: head_branch.map(str::to_owned),
        }
    }

    pub fn classify(&self, uri: &str) -> Option<DescriptionImage> {
        DescriptionImage::parse(uri, self.head_branch.as_deref())
    }

    pub async fn load(
        &self,
        providers: &ProviderService,
        image: &DescriptionImage,
    ) -> Result<Vec<u8>, Error> {
        let connection = providers.connection(&self.connection).await?;
        let Adapter::GitHub(github) = &connection.adapter else {
            return Err(Error::Validation { reason: UNSUPPORTED_CONNECTION.to_owned() });
        };
        let repository = RepositoryIdentity::new(
            github.scope().clone(),
            RemoteRepositoryId::new(&self.remote_id)?,
            RepositoryLocator::parse(&self.full_path)?,
        );
        github.description_image(&repository, image).await
    }
}
