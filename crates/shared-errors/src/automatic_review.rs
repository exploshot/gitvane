#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
pub enum AutomaticReviewRejection {
    #[error("the daily limit must be between 1 and 100 reviews")]
    DailyLimitInvalid,
    #[error("the kind of finding is not a short lowercase name")]
    PatternInvalid,
    #[error("the review task does not name two different commits")]
    TaskInvalid,
    #[error("the agent did not answer in the required form")]
    OutputMalformed,
    #[error("the review or its finding is not stored any more")]
    NotStored,
    #[error("the review waited too long for its turn")]
    WaitedTooLong,
}
