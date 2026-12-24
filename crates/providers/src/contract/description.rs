use std::future::Future;

use serde_json::Value;
use shared_errors::{Error, Result};

use super::dto::{ChangeRequest, WriteOutcome};
use crate::wire;

const DESCRIPTION_READBACK_MISMATCH: &str =
    "the provider confirmed the description update but the read-back body does not match";
const DESCRIPTION_HEAD_MOVED: &str =
    "the head moved during description update: the read-back head no longer matches expected_head";
const DESCRIPTION_BODY_STALE: &str =
    "the description changed since it was last read: refresh before writing";
const DESCRIPTION_BODY_FIELD: &str = "body";
const EXPECTED_HEAD_FIELD: &str = "expected_head";
const TITLE_FIELD: &str = "title";

// Shared by GitLab's PUT-based description update.
pub(crate) fn validate_outgoing_description(body: &str) -> Result<String> {
    let checked = wire::prose_str(body, DESCRIPTION_BODY_FIELD)?;
    crate::stack_markers::assert_markers_well_formed(&checked)?;
    Ok(checked)
}

pub(crate) fn confirm_title(value: &Value, title: &str) -> Result<()> {
    if wire::text(value, TITLE_FIELD)? != title {
        return Err(wire::rejected(TITLE_FIELD));
    }
    Ok(())
}

pub(crate) fn description_body_stale(number: u64, provider: &str) -> Error {
    Error::Provider {
        provider: provider.to_string(),
        detail: format!("{DESCRIPTION_BODY_STALE}: change request {number}"),
    }
}

pub(crate) fn confirm_description(
    verified: ChangeRequest,
    expected_head: &str,
    body: &str,
    number: u64,
    fault: Option<String>,
    provider: &str,
) -> Result<WriteOutcome<ChangeRequest>> {
    if !verified.anchors_to(expected_head) {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{DESCRIPTION_HEAD_MOVED}: change request {number} expected '{expected_head}', \
                 found '{}'",
                verified.head_oid
            ),
        });
    }
    if verified.body != body {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{DESCRIPTION_READBACK_MISMATCH}: change request {number} description was not \
                 applied as sent"
            ),
        });
    }
    Ok(WriteOutcome::confirmed(verified, fault))
}

pub(crate) fn prepare_description(expected_head: &str, body: &str) -> Result<(String, String)> {
    Ok((
        wire::commit_oid(expected_head, EXPECTED_HEAD_FIELD)?,
        validate_outgoing_description(body)?,
    ))
}

pub(crate) struct DescriptionUpdate<'a> {
    pub(crate) expected_head: &'a str,
    pub(crate) expected_body: &'a str,
    pub(crate) body: &'a str,
    pub(crate) number: u64,
    pub(crate) provider: &'a str,
}

pub(crate) async fn update_description<W, WF, R, RF>(
    current: ChangeRequest,
    update: DescriptionUpdate<'_>,
    write: W,
    reread: R,
) -> Result<WriteOutcome<ChangeRequest>>
where
    W: FnOnce(String) -> WF,
    WF: Future<Output = Result<WriteOutcome<Value>>>,
    R: FnOnce() -> RF,
    RF: Future<Output = Result<ChangeRequest>>,
{
    let DescriptionUpdate { expected_head, expected_body, body, number, provider } = update;
    if current.head_oid != expected_head {
        return Err(wire::review_head_changed());
    }
    if current.body != expected_body {
        return Err(description_body_stale(number, provider));
    }
    let outcome = write(body.to_owned()).await?;
    let (_, fault) = match outcome.into_parts() {
        Ok(parts) => parts,
        Err(uncertain) => return Ok(uncertain),
    };
    let verified = reread().await?;
    confirm_description(verified, expected_head, body, number, fault, provider)
}
