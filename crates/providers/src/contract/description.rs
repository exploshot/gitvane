use serde_json::Value;
use shared_errors::Result;

use crate::wire;

const DESCRIPTION_BODY_FIELD: &str = "body";
const TITLE_FIELD: &str = "title";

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
