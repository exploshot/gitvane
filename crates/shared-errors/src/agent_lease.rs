#[derive(Debug, thiserror::Error)]
pub enum AgentLeaseAdvisoryError {
    #[error("agent lease advisory exceeds its byte limit")]
    InputTooLarge,
    #[error("agent lease advisory schema is unsupported")]
    UnsupportedSchema,
    #[error("agent lease advisory field {field} is invalid")]
    InvalidField { field: &'static str },
    #[error("agent lease advisory JSON decoding failed")]
    Decode {
        #[source]
        source: std::io::Error,
    },
    #[error("agent lease advisory JSON encoding failed")]
    Encode {
        #[source]
        source: std::io::Error,
    },
}
