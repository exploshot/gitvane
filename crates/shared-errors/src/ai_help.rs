use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpRefusal {
    #[error("AI help is off; configure it with gv ai set")]
    Off,
    #[error("the service did not answer; make sure it is running, then try again")]
    ServiceNotRunning,
    #[error("GitVane could not connect to the service")]
    ServiceUnreachable,
    #[error("the connection to the service ended before the answer arrived")]
    AnswerInterrupted,
    #[error("the configured model is not offered by this service")]
    ModelMissing,
    #[error("the service did not accept the key; check the key of the chosen account")]
    WrongKey,
    #[error("the service asks for a key; connect it as an account that has one")]
    KeyRequired,
    #[error("the answer was cut off before it finished; shorten the material or try again")]
    AnswerCutOff,
    #[error("the service answered in a format GitVane did not understand")]
    FormatNotUnderstood,
    #[error("the instruction is larger than AI help allows")]
    InstructionTooLarge,
    #[error("the service answered without any text")]
    EmptyAnswer,
    #[error("the service offers more models than GitVane reads")]
    ModelListTooLarge,
    #[error("the material is larger than AI help allows, even after shortening")]
    MaterialTooLarge,
    #[error("the service did not answer within the time GitVane allows")]
    TimedOut,
    #[error("the service tried to redirect to another host; the request was refused")]
    RedirectRefused,
    #[error("the request was cancelled")]
    Cancelled,
    #[error(
        "this address, model and account need repository consent; run gv ai consent <repository>"
    )]
    ConsentRequired,
    #[error("consent for this repository was declined")]
    ConsentDeclined,
    #[error("a service on this computer needs no consent")]
    ConsentNotNeeded,
    #[error("this request may cost money; its size must be shown before it is sent")]
    SizeNotShown,
    #[error("the AI help service was changed after it was shown; look at it again")]
    ServiceChanged,
    #[error(
        "the repository in this folder was replaced by another copy after it was shown; look at it again"
    )]
    RepositoryChanged,
    #[error(
        "AI help account is missing, disabled or incompatible; choose an enabled OpenRouter or OpenAI-compatible account and grant consent again"
    )]
    AccountUnavailable,
    #[error("AI help works only with a repository on this computer")]
    RemoteRepository,
    #[error(
        "AI help with an account cannot be used in this folder: its file system does not record when the repository was created, so GitVane cannot tell this copy from another one"
    )]
    CreationTimeUnavailable,
    #[error("this address is not allowed; use https, or an address on this computer")]
    AddressNotAllowed,
}
