use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
use providers::github_blob;
use shared_errors::Error;

use crate::{
    issue_intake::IssueIntake, provider_adapter::Adapter, provider_service::ProviderService,
};

const UNSUPPORTED_CONNECTION: &str = "Description images load only through a GitHub connection";
const NOT_A_BARE_NAME: [char; 3] = ['/', '\\', ':'];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DescriptionImage {
    Provider(github_blob::DescriptionImage),
    TrackerAttachment(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DescriptionImageScope {
    Repository {
        connection: String,
        remote_id: String,
        full_path: String,
        head_branch: Option<String>,
    },
    Issue {
        connection: String,
        issue_id: String,
    },
}

impl DescriptionImageScope {
    pub fn classify(&self, uri: &str) -> Option<DescriptionImage> {
        match self {
            Self::Repository { head_branch, .. } => {
                github_blob::DescriptionImage::parse(uri, head_branch.as_deref())
                    .map(DescriptionImage::Provider)
            }
            Self::Issue { .. } => (!uri.is_empty() && !uri.contains(NOT_A_BARE_NAME))
                .then(|| DescriptionImage::TrackerAttachment(uri.to_owned())),
        }
    }

    pub async fn load(
        &self,
        providers: &ProviderService,
        issues: &IssueIntake,
        image: &DescriptionImage,
    ) -> Result<Vec<u8>, Error> {
        match (self, image) {
            (
                Self::Repository { connection, remote_id, full_path, .. },
                DescriptionImage::Provider(image),
            ) => {
                let connection = providers.connection(connection).await?;
                let Adapter::GitHub(github) = &connection.adapter else {
                    return Err(unsupported());
                };
                let repository = RepositoryIdentity::new(
                    github.scope().clone(),
                    RemoteRepositoryId::new(remote_id)?,
                    RepositoryLocator::parse(full_path)?,
                );
                github.description_image(&repository, image).await
            }
            (Self::Issue { connection, issue_id }, DescriptionImage::TrackerAttachment(name)) => {
                issues.attachment_image(connection, issue_id, name).await
            }
            _ => Err(unsupported()),
        }
    }
}

fn unsupported() -> Error {
    Error::Validation { reason: UNSUPPORTED_CONNECTION.to_owned() }
}
