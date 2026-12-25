use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;

use crate::{
    GitEnvironmentPolicy, commit_writer::RawIdentity, programs::signer::Signer, repository::git_err,
};

const OPERATION: &str = "create_tag";

pub(crate) fn write_tag_object(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: &str,
    target: Oid,
    tagger: &RawIdentity,
    message: &[u8],
    sign: bool,
) -> Result<Oid, Error> {
    let object = repo.find_object(target, None).map_err(|error| git_err(OPERATION, error))?;
    let kind = object
        .kind()
        .ok_or_else(|| Error::Validation { reason: "tag target has no object type".to_owned() })?;
    let mut payload =
        format!("object {target}\ntype {}\ntag {name}\ntagger ", kind.str()).into_bytes();
    payload.extend_from_slice(&tagger.bytes()?);
    payload.extend_from_slice(b"\n\n");
    payload.extend_from_slice(message);
    if sign {
        let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
        let identity = format!(
            "{} <{}>",
            String::from_utf8_lossy(&tagger.name),
            String::from_utf8_lossy(&tagger.email)
        );
        let signature =
            Signer::configured(&config, &identity)?.sign(repo, policy, &payload, None)?;
        payload.extend_from_slice(&signature);
    }
    repo.odb()
        .and_then(|odb| odb.write(ObjectType::Tag, &payload))
        .map_err(|error| git_err(OPERATION, error))
}
