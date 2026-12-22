use serde_json::{Value, json};

pub fn repository_issue_node(web_url: &str, number: u64, state: &str, title: &str) -> Value {
    json!({
        "number": number, "state": state, "title": title, "body": "",
        "url": format!("{web_url}/issues/{number}"),
        "updatedAt": "2026-10-07T09:30:00Z",
        "author": {"__typename": "User", "login": "author"},
        "assignedActors": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "labels": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "comments": {"totalCount": 0}
    })
}

pub fn repository_issues_page(nodes: &[Value], end_cursor: Option<&str>) -> Value {
    json!({"data": {
        "repository": {"databaseId": 42, "hasIssuesEnabled": true, "issues": {
            "nodes": nodes,
            "pageInfo": {"hasNextPage": end_cursor.is_some(), "endCursor": end_cursor}
        }},
        "rateLimit": {"cost": 1}
    }})
}
