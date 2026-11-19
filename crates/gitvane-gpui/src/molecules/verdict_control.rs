use crate::model::ReviewVerdict;

pub struct VerdictControl {
    pub verdict: ReviewVerdict,
    pub blocked: Option<&'static str>,
}
