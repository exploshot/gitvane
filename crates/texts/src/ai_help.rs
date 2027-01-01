use shared_types::ai_help::{AiHelpConsentScope, MaterialOmission, MaterialShortenReason};

use crate::{Text, copy};

pub fn consent_asked(scope: AiHelpConsentScope) -> Text {
    match scope {
        AiHelpConsentScope::StagedChanges => copy::AI_CONSENT_ASKED_STAGED,
        AiHelpConsentScope::History => copy::AI_CONSENT_ASKED_HISTORY,
        AiHelpConsentScope::CodeSearch => copy::AI_CONSENT_ASKED_CODE_SEARCH,
    }
}

pub fn consent_scope(scope: AiHelpConsentScope) -> Text {
    match scope {
        AiHelpConsentScope::StagedChanges => copy::AI_CONSENT_SCOPE_STAGED,
        AiHelpConsentScope::History => copy::AI_CONSENT_SCOPE_HISTORY,
        AiHelpConsentScope::CodeSearch => copy::AI_CONSENT_SCOPE_CODE_SEARCH,
    }
}

pub fn left_out(reason: &MaterialOmission) -> String {
    match reason {
        MaterialOmission::SecretLooking => copy::AI_LEFT_OUT_SECRET,
        MaterialOmission::Ignored => copy::AI_LEFT_OUT_IGNORED,
        MaterialOmission::Binary => copy::AI_LEFT_OUT_BINARY,
        MaterialOmission::Budget => copy::AI_LEFT_OUT_BUDGET,
        MaterialOmission::TooLarge => copy::AI_LEFT_OUT_TOO_LARGE,
        MaterialOmission::OutsideRepository => copy::AI_LEFT_OUT_OUTSIDE,
        MaterialOmission::NotRegularFile => copy::AI_LEFT_OUT_NOT_REGULAR,
        MaterialOmission::Missing => copy::AI_LEFT_OUT_MISSING,
        MaterialOmission::Unreadable { detail } => return copy::ai_left_out_unreadable(detail),
    }
    .to_owned()
}

pub fn shortened(reason: MaterialShortenReason) -> Text {
    match reason {
        MaterialShortenReason::Generated => copy::AI_SHORTENED_GENERATED,
        MaterialShortenReason::LockFile => copy::AI_SHORTENED_LOCK_FILE,
        MaterialShortenReason::LongContext => copy::AI_SHORTENED_LONG,
    }
}
