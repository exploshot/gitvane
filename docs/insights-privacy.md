# Repository insights privacy rule

GitVane insights describe repositories, files, and branches. They may summarize checks, pull requests, and agent types within a repository, but never evaluate individual contributors. This rule applies to the GUI, `gv --json`, and data exposed to agents through MCP.

- Do not add per-author leaderboards, productivity scores, per-person activity charts, or author-ranked aggregates to an insights DTO, cache, command, or view.
- An author filter may narrow a repository, file, or branch view. It must not turn the result into a comparison or ranking of people.
- Rank files, commits, branches, or checks when that helps a workflow. A CODEOWNERS coverage gap describes a file or directory, not the activity of an owner.
- The same privacy boundary applies to exports and agent context. Omitting a chart from the GUI does not make a per-person aggregate acceptable in `gv --json` or MCP.

Repository insights computation belongs in `crates/workspace-runtime` over the existing history index, shared by the GUI, daemon, and `gv`. Derived results belong in a rebuildable `redb` cache in `crates/store`. New repository insights DTOs belong in `crates/shared-types/src/repository_insights.rs` so the frontend contract test covers them. The GPUI app reads them through `workspace-runtime`; `gv` will expose the same data with `--json` for MCP clients. When a repository, path, worktree, or remote session is unavailable, return a typed unavailable state rather than stale or misleading insight data.

This contract governs NGG-1692, NGG-1693, NGG-1695, and NGG-1697 through NGG-1705. Each feature retains its own acceptance tests and scope.
