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

const IDENTIFIER_SEGMENTS_AFTER: [(&str, usize); 3] =
    [("projects", 1), ("repos", 2), ("repositories", 1)];

fn kind_segments<'a>(url: &'a Url) -> Option<Vec<&'a str>> {
    let mut kinds = Vec::new();
    let mut identifiers_left = 0;
    for segment in url.path_segments()? {
        if identifiers_left > 0 {
            identifiers_left -= 1;
            continue;
        }
        kinds.push(segment);
        if let Some((_, count)) =
            IDENTIFIER_SEGMENTS_AFTER.iter().find(|(name, _)| *name == segment)
        {
            identifiers_left = *count;
        }
    }
    Some(kinds)
}

pub fn resource_noun(url: &Url) -> Option<&'static str> {
    kind_segments(url)?.iter().rev().find_map(|segment| {
        RESOURCE_NOUNS.iter().find(|(name, _)| name == segment).map(|(_, noun)| *noun)
    })
}

pub fn repository_noun(url: &Url) -> Option<&'static str> {
    kind_segments(url)?.iter().find_map(|segment| {
        REPOSITORY_NOUNS.iter().find(|(name, _)| name == segment).map(|(_, noun)| *noun)
    })
}
