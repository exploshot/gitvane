use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpRefusal {
    #[error("AI help is off; configure it with gv ai set")]
    Off,
    #[error("the service did not answer; make sure it is running, then try again")]
    ServiceNotRunning,
    #[error("the configured model is not offered by this service")]
    ModelMissing,
    #[error(
        "the service did not accept the key; replace it with gv account model replace-key <account>"
    )]
    WrongKey,
    #[error("the answer was cut off before it finished; shorten the material or try again")]
    AnswerCutOff,
    #[error("the service answered in a format GitVane did not understand")]
    FormatNotUnderstood,
    #[error("the instruction is larger than AI help allows")]
    InstructionTooLarge,
    #[error("the material is larger than AI help allows, even after shortening")]
    MaterialTooLarge,
    #[error("the service did not answer within the time GitVane allows")]
    TimedOut,
    #[error("the service tried to redirect to another host; the request was refused")]
    RedirectRefused,
    #[error("the request was cancelled")]
    Cancelled,
    #[error(
        "this address, model and account need repository consent; run gv ai consent <repository> --allow or --decline"
    )]
    ConsentRequired,
    #[error("consent for this repository was declined")]
    ConsentDeclined,
    #[error("this address is not allowed; use https, or an address on this computer")]
    AddressNotAllowed,
}
