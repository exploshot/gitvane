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

fn routes(host: &str) -> Option<&'static [Route]> {
    match host {
        "api.anthropic.com" => Some(ANTHROPIC),
        "api.openai.com" => Some(OPENAI),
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
