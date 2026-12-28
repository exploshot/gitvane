use reqwest::Url;

use crate::egress::EgressMethod;

struct Route {
    method: EgressMethod,
    path: &'static str,
    query: &'static [&'static str],
}

const fn get(path: &'static str, query: &'static [&'static str]) -> Route {
    Route { method: EgressMethod::Get, path, query }
}

const fn post(path: &'static str, query: &'static [&'static str]) -> Route {
    Route { method: EgressMethod::Post, path, query }
}

const CLAUDE_QUERY: &[&str] = &["beta"];
const CODEX_MODELS_QUERY: &[&str] = &["client_version"];
const ANTHROPIC: &[Route] = &[
    post("/v1/messages", CLAUDE_QUERY),
    post("/v1/messages/count_tokens", CLAUDE_QUERY),
    get("/v1/models", &["beta", "limit", "after_id", "before_id"]),
];
const OPENAI: &[Route] = &[post("/v1/responses", &[]), get("/v1/models", CODEX_MODELS_QUERY)];
const CHATGPT: &[Route] = &[
    post("/backend-api/codex/responses", &[]),
    get("/backend-api/codex/responses", &[]),
    post("/backend-api/codex/responses/compact", &[]),
    post("/backend-api/codex/alpha/search", &[]),
    get("/backend-api/codex/models", CODEX_MODELS_QUERY),
    get("/backend-api/wham/accounts/check", &[]),
    get("/backend-api/wham/config/bundle", &[]),
];
const CHATGPT_GOV: &[Route] = &[
    post("/backend-api/codex/responses", &[]),
    get("/backend-api/codex/responses", &[]),
    post("/backend-api/codex/responses/compact", &[]),
    post("/backend-api/codex/alpha/search", &[]),
    get("/backend-api/codex/models", CODEX_MODELS_QUERY),
];
const CODEX_AUTH: &[Route] = &[post("/oauth/token", &[])];
const GOOGLE_TOKEN: &[Route] = &[post("/token", &[])];
const GOOGLE_PROFILE: &[Route] = &[get("/oauth2/v2/userinfo", &[])];
const GOOGLE_MODELS: &[Route] = &[
    post("/v1internal:loadCodeAssist", &[]),
    post("/v1internal:onboardUser", &[]),
    post("/v1internal:fetchAvailableModels", &[]),
    post("/v1internal:fetchUserInfo", &[]),
    post("/v1internal:fetchAdminControls", &[]),
    post("/v1internal:listExperiments", &[]),
    post("/v1internal:retrieveUserQuotaSummary", &[]),
    post("/v1internal:streamGenerateContent", &["alt"]),
];
const GOOGLE_LICENCES: &[Route] = &[get("/v1beta:fetchLicenses", &[])];

fn routes(host: &str) -> Option<&'static [Route]> {
    match host {
        "api.anthropic.com" => Some(ANTHROPIC),
        "api.openai.com" => Some(OPENAI),
        "chatgpt.com" => Some(CHATGPT),
        "gov.chatgpt.com" => Some(CHATGPT_GOV),
        "auth.openai.com" => Some(CODEX_AUTH),
        "accounts.google.com" => Some(&[]),
        "oauth2.googleapis.com" => Some(GOOGLE_TOKEN),
        "www.googleapis.com" => Some(GOOGLE_PROFILE),
        "daily-cloudcode-pa.googleapis.com"
        | "cloudcode-pa.googleapis.com"
        | "aicode.googleapis.com" => Some(GOOGLE_MODELS),
        "businessaicode.googleapis.com" => Some(GOOGLE_LICENCES),
        _ => None,
    }
}

pub(crate) fn path_refused(host: &str, method: &EgressMethod, url: &Url) -> bool {
    routes(host).is_some_and(|routes| {
        !routes.iter().any(|route| {
            route.method == *method
                && route.path == url.path()
                && url.query_pairs().all(|(name, _)| route.query.contains(&name.as_ref()))
        })
    })
}
