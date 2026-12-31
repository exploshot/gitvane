consequence-signatures-lost = { $commits ->
    [one] { $commits } signed commit loses its signature.
   *[other] { $commits } signed commits lose their signature.
}
consequence-branches-above = Branches built on rewritten commits keep the old ones: { $branches }.
consequence-more-branches = { $rest } more
consequence-branch-and-more = { $branch } and { $rest } more
consequence-landed = { $branch } landed as { $commit } on { $target } "{ $subject }".
consequence-nothing-lost = No commits are lost: another branch, tag or HEAD keeps them.
consequence-commits-lost = { $commits ->
    [one] { $commits } commit would be reachable from nowhere else.
   *[other] { $commits } commits would be reachable from nowhere else.
}
consequence-commits-lost-capped = At least { $commits } commits would be reachable from nowhere else.
consequence-merged = Merged: yes.
consequence-not-merged = Merged: no.
consequence-merged-unknown = Merged: not known.
consequence-published = Published: yes.
consequence-not-published = Published: no.
consequence-tag-commit-kept = The tagged commit stays reachable without this tag.
consequence-tag-commit-lost = Nothing else reaches the tagged commit.
consequence-tag-commit-unknown = Whether the tagged object stays reachable is not known.
consequence-stash-files = { $files ->
    [one] { $files } file is in this stash.
   *[other] { $files } files are in this stash.
}
consequence-stash-files-capped = At least { $files } files are in this stash.
consequence-stash-only-copy = No branch or tag holds these changes: this is the only copy.
consequence-stash-also-held = A branch or tag also holds this commit.
consequence-files = { $files ->
    [one] { $files } file, { $bytes } bytes on disk.
   *[other] { $files } files, { $bytes } bytes on disk.
}
consequence-files-capped = At least { $files } files, { $bytes } bytes on disk.
consequence-files-kept = A copy is kept under Discarded changes.
consequence-files-lost = { $lost ->
    [one] No copy can be kept: { $lost } file would be gone for good.
   *[other] No copy can be kept: { $lost } files would be gone for good.
}
consequence-files-partly-lost = { $lost ->
    [one] { $lost } file cannot be saved and would be gone for good; a copy of the rest is kept under Discarded changes.
   *[other] { $lost } files cannot be saved and would be gone for good; a copy of the rest is kept under Discarded changes.
}
rewrite-check-capped = Only the newest { $checked } commits were checked; none were found on a remote. Older commits might already be published.
rewrite-check-incomplete = Could not check all remote branches. These commits might already be on a remote.
rewrite-commits-on-branch = { $commits } on { $branch }
rewrite-default-branch = Default branch: revert is safer, others may have this.
rewrite-own-commits = These are your commits.
rewrite-others-may-have = Others may have this work.
rewrite-published-one = 1 commit is already on { $places }.
rewrite-published = { $commits } commits are already on a remote ({ $places }).
rewrite-published-capped = At least { $commits } commits are already on a remote ({ $places }).
rewrite-needs-overwrite = Rewriting needs a remote overwrite.
rewrite-last-fetch = Last fetch: { $age }.
rewrite-last-fetch-unknown = Last fetch unknown.
