# Worktree WIP comparison

Given a worktree and a target ref, resolve both tips to commits and find their merge base. Compare the merge-base tree directly with the worktree's effective final state: committed HEAD content, staged index content, unstaged edits, and untracked files. The target's own post-base changes are outside this diff. Unrelated histories are refused.

The branch commits and workdir edits are sequential states in the same worktree. A direct base-to-final-state diff resolves overlap by the live final content. A file changed in a branch commit and edited again in the workdir appears once. If the workdir restores its base content, its net diff disappears. No patch concatenation or cross-branch content merge is involved.

The comparison is live. Refresh after refs, index, or workdir files change; context expansion checks source identity before reading more lines.
