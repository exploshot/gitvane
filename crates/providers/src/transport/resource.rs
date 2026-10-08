use reqwest::Url;

const RESOURCE_NOUNS: [(&str, &str); 15] = [
    ("merge_requests", "merge request"),
    ("pulls", "pull request"),
    ("issues", "issue"),
    ("projects", "project"),
    ("repos", "repository"),
    ("repositories", "repository"),
    ("pipelines", "pipeline"),
    ("jobs", "job"),
    ("discussions", "discussion"),
    ("notes", "note"),
    ("approvals", "approval"),
    ("commits", "commit"),
    ("statuses", "commit status"),
    ("personal_access_tokens", "access token"),
    ("user", "user"),
];

const REPOSITORY_NOUNS: [(&str, &str); 3] =
    [("projects", "project"), ("repos", "repository"), ("repositories", "repository")];

pub fn resource_noun(url: &Url) -> Option<&'static str> {
    let segments: Vec<&str> = url.path_segments()?.collect();
    segments.iter().rev().find_map(|segment| {
        RESOURCE_NOUNS.iter().find(|(name, _)| name == segment).map(|(_, noun)| *noun)
    })
}

pub fn repository_noun(url: &Url) -> Option<&'static str> {
    let segments: Vec<&str> = url.path_segments()?.collect();
    segments.iter().find_map(|segment| {
        REPOSITORY_NOUNS.iter().find(|(name, _)| name == segment).map(|(_, noun)| *noun)
    })
}
