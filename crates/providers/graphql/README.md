github.schema.graphql is https://raw.githubusercontent.com/octokit/graphql-schema/main/schema.graphql at octokit/graphql-schema commit 35101cbbe5e9d8aaf38d8436a0d2db11c8e93c9e (2026-11-29).
It lacks PullRequest.stackEntry, so the sync and inbox documents stay out of the typed set (NGG-3442).
